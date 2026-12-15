//! Frame publication and slide progression on the existing display leases.
use super::*;
/// A page slide between the launcher and an app (`hub::transition`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slide {
    Idle,
    /// Waiting for the plane to release the shadow so the old page can be
    /// copied into the snapshot.
    Pending(Direction),
    /// Uploading slide frames.
    Running {
        direction: Direction,
        start_ms: u64,
    },
    /// One last full upload of the new page.
    Finishing,
}

pub(crate) struct Frames {
    pub slide: Slide,
    pointer_until: Option<u64>,
    script_until: Option<u64>,
    pub clear_on_fox: bool,
    pub last_camera_frame: u32,
    pub last_eeg: Option<crate::services::eeg::Stamp>,
    pub management_frame_submitted: bool,
    pub saving_frame_submitted: u32,
    pub skin_loading_rendered: bool,
    pub skin_loading_frame_submitted: bool,
}
impl Frames {
    pub const fn new() -> Self {
        Self {
            slide: Slide::Idle,
            pointer_until: None,
            script_until: None,
            clear_on_fox: false,
            last_camera_frame: 0,
            last_eeg: None,
            management_frame_submitted: false,
            saving_frame_submitted: 0,
            skin_loading_rendered: false,
            skin_loading_frame_submitted: false,
        }
    }
    pub(super) fn script_edge(&mut self, now_ms: u64) {
        self.script_until = Some(now_ms.saturating_add(50));
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        ui: &mut Ui<AppMsg>,
        app: &mut MosaicoApp,
        control: &FoxControl,
        port: &mut DisplayPort,
        plane: &mut PlaneUi,
        elapsed_ms: u32,
        now_ms: u64,
        plane_size: (u16, u16),
        pending_touch: &mut bool,
        pending_management: bool,
        preferences: crate::services::settings::device::Preferences,
    ) {
        if self.slide == Slide::Idle {
            port.discard_snapshot();
        }
        // ---- render into a free slot, then hand the frame to the plane ----
        let rendered_before_tick = control.rendered_frames();
        #[cfg(feature = "display-metrics")]
        let tick_started = now_us();
        if let Err(error) = ui.tick(elapsed_ms) {
            warn!("ui_task: Ui::tick rejected: {error}");
        }
        let script_screen = is_external_page(app.page()) && foreground::screen_open();
        if !script_screen || self.slide != Slide::Idle {
            self.script_until = None;
        }
        if !script_screen {
            port.discard_spare_shadow();
        }
        if app.page() == Page::Home || self.slide != Slide::Idle || script_screen {
            self.pointer_until = None;
        } else if port.poll_pointer() {
            // Dispatch input on the UI thread even while DMA owns the shadow.
            // Keep the first small visual response interactive for up to 50 ms.
            self.pointer_until = Some(now_ms.saturating_add(50));
        }
        if app.page() == Page::Home {
            if let Some(canvas) = control.take_frame() {
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.render kind=home end={} us={}",
                    now_us(),
                    now_us().saturating_sub(tick_started)
                );
                plane.submit(PlaneJob {
                    shutdown_low_battery: false,
                    shutdown_sleep: buttons::shutdown_requested()
                        && control.shutdown_sleep_frame_since(rendered_before_tick),
                    canvas: Frame::Pool(canvas),
                    size: plane_size,
                    at: None,
                    damage: None,
                    clear_outside: core::mem::take(&mut self.clear_on_fox),
                    urgent: core::mem::take(pending_touch),
                });
            }
        } else if self.slide != Slide::Idle {
            self.slide = step_slide(self.slide, ui, app, port, plane, now_ms);
        } else if script_screen {
            // The script owns the screen: copy its presented frame into the
            // shadow and upload the damage; LVGL stays paused.
            let idle = !port.is_busy();
            let blits = if idle || port.can_write_full_frame() {
                foreground::take_frame(!idle)
            } else {
                None
            };
            #[cfg(feature = "canvas-trace")]
            let canvas_id = blits.as_ref().map(|(id, _)| *id);
            let frame = if let Some((id, blits)) = blits {
                #[cfg(any(feature = "display-metrics", feature = "canvas-trace"))]
                let copy_started = now_us();
                let frame = blits
                    .full_screen_pixels()
                    .map(|pixels| port.write_full_frame(pixels));
                if frame.is_none() {
                    for b in &blits {
                        // SAFETY: the app is suspended and the publication
                        // keeps the framebuffer readable through this copy.
                        unsafe {
                            port.write_rect((b.x0, b.y0, b.x1, b.y1), b.pixels, b.stride);
                        }
                    }
                }
                #[cfg(feature = "display-metrics")]
                {
                    let end = now_us();
                    info!("display.blit end={} us={}", end, end - copy_started);
                }
                // Return the framebuffer borrow before waking its writer.
                drop(blits);
                foreground::frame_done(
                    id,
                    #[cfg(feature = "canvas-trace")]
                    copy_started,
                );
                frame
            } else {
                None
            };
            if let Some((screen, damage)) = frame.or_else(|| port.take_frame()) {
                #[cfg(feature = "canvas-trace")]
                let screen = {
                    let mut screen = screen;
                    screen.canvas_id = canvas_id;
                    screen
                };
                plane.submit(PlaneJob {
                    shutdown_low_battery: false,
                    shutdown_sleep: false,
                    canvas: Frame::Screen(screen),
                    size: (WIDTH as u16, HEIGHT as u16),
                    at: Some((0, 0)),
                    damage: Some(damage),
                    clear_outside: false,
                    // The plane re-checks the final damage after recovery.
                    urgent: damage.take_response(&mut self.script_until, now_ms),
                });
            }
        } else if !port.is_busy() {
            let skin_feedback_on_frame = self.skin_loading_rendered;
            #[cfg(feature = "display-metrics")]
            let _ = lvgl_port::take_flush_stats();
            #[cfg(feature = "display-metrics")]
            let _ = crate::shell::theme::font::metrics::take();
            #[cfg(feature = "display-metrics")]
            let render_started = now_us();
            let stamp = app
                .eeg
                .as_ref()
                .map(|s| s.stamp)
                .filter(|s| app.page() == Page::App(AppId::EegReplay) && s.window != 0);
            let retry = stamp.is_some() && crate::services::eeg::device::take_retry();
            if stamp.is_some() && (retry || stamp != self.last_eeg) {
                // Force the reconciled snapshot into the shadow before tagging the lease.
                if retry {
                    port.invalidate_all();
                }
                port.render_now();
            }
            #[cfg(feature = "display-metrics")]
            let poll_flush = lvgl_port::take_flush_stats();
            #[cfg(feature = "display-metrics")]
            let _ = crate::shell::theme::font::metrics::take();
            #[cfg(feature = "display-metrics")]
            let handler_started = now_us();
            #[cfg(feature = "display-metrics")]
            crate::services::display::refresh_metrics::begin();
            ui.timer_handler();
            #[cfg(feature = "display-metrics")]
            let handler_end = now_us();
            #[cfg(feature = "display-metrics")]
            let refresh = crate::services::display::refresh_metrics::finish();
            #[cfg(feature = "display-metrics")]
            let render_us = handler_end.saturating_sub(render_started);
            #[cfg(feature = "display-metrics")]
            let handler_us = handler_end.saturating_sub(handler_started);
            #[cfg(feature = "display-metrics")]
            let flush = lvgl_port::take_flush_stats();
            #[cfg(feature = "display-metrics")]
            let font = crate::shell::theme::font::metrics::take();

            // Callbacks fired by the timer handler only queue messages.
            match ui.drain(app, DRAIN_MAX) {
                Ok(_) => {
                    self.skin_loading_rendered = app.page() == Page::App(AppId::Settings)
                        && app.settings_page()
                            == crate::shell::pages::settings::model::Page::Character
                        && app.settings_session().loading_skin.is_some();
                }
                Err(error) => warn!("ui_task: Ui::drain rejected: {error}"),
            }

            apps::set_ui_management_pending(app.management_busy());
            if app.page() == Page::App(AppId::Camera) {
                if let Some(frame) = crate::services::camera::task::frame() {
                    if frame.sequence != self.last_camera_frame {
                        // The Arc retains the completed CPU buffer while the
                        // shadow receives it; camera DMA uses a different buffer.
                        unsafe {
                            port.write_rect(
                                (60, 96, 420, 366),
                                frame.pixels.as_ptr().cast(),
                                360 * 2,
                            );
                        }
                        self.last_camera_frame = frame.sequence;
                    }
                }
            }
            if let Some((mut screen, damage)) = port.take_frame() {
                screen.eeg = stamp;
                self.last_eeg = stamp;
                #[cfg(feature = "display-metrics")]
                let draw_end_us = now_us();
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.draw end={} pointer_us={} handler_us={} flush_us={} flush_calls={} flush_pixels={}",
                    draw_end_us, handler_started.saturating_sub(render_started), handler_us,
                    flush.us, flush.calls, flush.pixels
                );
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.lvgl end={} refr_us={} draw_us={} refr_n={} draw_n={} idle_n={} bad={}",
                    draw_end_us, refresh.refresh_us, refresh.render_us,
                    refresh.refresh_calls, refresh.render_calls, refresh.without_render, refresh.invalid
                );
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.poll end={} flush_us={} flush_calls={} flush_pixels={}",
                    draw_end_us, poll_flush.us, poll_flush.calls, poll_flush.pixels
                );
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.font end={} dsc_us={} bitmap_us={} dsc_calls={} bitmap_calls={}",
                    draw_end_us, font.dsc_us, font.bitmap_us, font.dsc_calls, font.bitmap_calls
                );
                #[cfg(feature = "display-metrics")]
                info!(
                    "display.render kind=screen end={} us={}",
                    now_us(),
                    render_us
                );
                if skin_feedback_on_frame {
                    self.skin_loading_frame_submitted = true;
                }
                // This is the LVGL busy-state frame; no foreground app
                // or transition frame. Its lease must finish before deletion.
                if pending_management && app.page() == Page::Launcher {
                    self.management_frame_submitted = true;
                }
                if app.page() == Page::App(AppId::Settings)
                    && !matches!(
                        app.settings_page(),
                        crate::shell::pages::settings::model::Page::Password
                            | crate::shell::pages::settings::model::Page::Proxy
                    )
                    && app.settings_session().info.saving
                {
                    self.saving_frame_submitted = preferences.saving_revision;
                }
                plane.submit(PlaneJob {
                    shutdown_low_battery: false,
                    shutdown_sleep: false,
                    canvas: Frame::Screen(screen),
                    size: (WIDTH as u16, HEIGHT as u16),
                    at: Some((0, 0)),
                    damage: Some(damage),
                    clear_outside: false,
                    urgent: damage.take_response(&mut self.pointer_until, now_ms),
                });
            }
        }
    }
}
/// Advance a page slide by one UI loop. LVGL is paused throughout: the new
/// page is rendered once up front and stays in the shadow.
fn step_slide(
    slide: Slide,
    ui: &mut Ui<AppMsg>,
    app: &mut MosaicoApp,
    port: &mut DisplayPort,
    plane: &mut PlaneUi,
    now_ms: u64,
) -> Slide {
    match slide {
        Slide::Idle => Slide::Idle,
        Slide::Pending(direction) => {
            if port.slide_busy() {
                return slide;
            }
            if !port.snapshot() {
                // A fragmented heap can still show the destination normally.
                port.invalidate_all();
                return Slide::Idle;
            }
            // Navigation can mark the view dirty after this loop's regular
            // drain (diagnostics and behavior commands do this). Reconcile before
            // rendering the target, while the snapshot still holds the old
            // pixels. Otherwise that work consumes the next animation step.
            if let Err(error) = ui.drain(app, DRAIN_MAX) {
                warn!("ui_task: slide preparation rejected: {error}");
                return slide;
            }
            port.render_now();
            Slide::Running {
                direction,
                // Preparing a native page can exceed a frame interval. Start
                // the animation after that work so it retains its full duration.
                start_ms: now_us() / 1000,
            }
        }
        Slide::Running {
            direction,
            start_ms,
        } => {
            let elapsed = now_ms.saturating_sub(start_ms);
            if elapsed >= transition::SLIDE_MS {
                return step_slide(Slide::Finishing, ui, app, port, plane, now_ms);
            }
            if let Some((new, old)) = port.take_slide() {
                plane.submit(PlaneJob {
                    shutdown_low_battery: false,
                    shutdown_sleep: false,
                    canvas: Frame::Slide {
                        new,
                        old,
                        direction,
                        offset: transition::offset(elapsed, WIDTH as u16),
                    },
                    size: (WIDTH as u16, HEIGHT as u16),
                    at: Some((0, 0)),
                    damage: None,
                    clear_outside: false,
                    urgent: false,
                });
            }
            slide
        }
        Slide::Finishing => match port.take_full_frame() {
            Some((screen, damage)) => {
                plane.submit(PlaneJob {
                    shutdown_low_battery: false,
                    shutdown_sleep: false,
                    canvas: Frame::Screen(screen),
                    size: (WIDTH as u16, HEIGHT as u16),
                    at: Some((0, 0)),
                    damage: Some(damage),
                    clear_outside: false,
                    urgent: false,
                });
                port.reset_pointer();
                Slide::Idle
            }
            None => slide,
        },
    }
}
