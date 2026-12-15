use super::{
    Adapter, lv,
    wire::{self, Change, POLL_ACTIONS, WidgetSpec},
};
use core::{ffi::CStr, ptr, ptr::NonNull};

#[test]
fn view_requests_use_the_host_root_and_release_only_owned_objects() {
    // This test owns LVGL and all its objects on one thread.
    unsafe {
        lv::lv_init();
        let display = lv::lv_display_create(480, 480);
        assert!(!display.is_null());
        let active = lv::lv_display_get_screen_active(display);
        let root = NonNull::new(lv::lv_obj_create(active)).unwrap();
        lv::lv_obj_set_size(root.as_ptr(), 440, 440);
        let sibling = lv::lv_label_create(root.as_ptr());
        lv::lv_label_set_text(sibling, c"Host label".as_ptr());

        {
            let mut adapter = Adapter::new(root);
            let label = || WidgetSpec {
                canvas: None,
                appearance: Default::default(),
                value: 0,
                position: [-3, 114],
                size: [416, 92],
                text: "启动 1 次",
            };
            let button = |y| WidgetSpec {
                canvas: None,
                appearance: wire::Appearance {
                    kind: wire::Kind::Button,
                    ..Default::default()
                },
                value: 0,
                position: [32, y],
                size: [260, 58],
                text: "刷新系统状态",
            };
            let mount =
                wire::encode_mount([label(), button(224), button(310)].into_iter()).unwrap();
            for truncated in 0..mount.len() {
                assert!(adapter.request(&mount[..truncated]).is_err());
            }
            assert_eq!(lv::lv_obj_get_child_count(root.as_ptr()), 1);
            assert!(adapter.request(&mount).unwrap().is_empty());
            assert!(adapter.request(&mount).is_err());
            assert_eq!(lv::lv_display_get_screen_active(display), active);

            let mounted = lv::lv_obj_get_child(root.as_ptr(), 1);
            let status = lv::lv_obj_get_child(mounted, 0);
            let click = |index| {
                lv::lv_obj_send_event(
                    lv::lv_obj_get_child(mounted, index),
                    lv::lv_event_code_t_LV_EVENT_CLICKED,
                    ptr::null_mut(),
                );
            };
            click(2);
            click(1);
            click(2);
            assert_eq!(adapter.request(&[POLL_ACTIONS]).unwrap(), [2, 1, 2]);
            assert!(adapter.request(&[POLL_ACTIONS]).unwrap().is_empty());

            let change = |index, text| Change {
                canvas: None,
                index,
                value: None,
                position: Some([12, 128]),
                size: Some([400, 80]),
                text: Some(text),
            };
            for bad in [change(6, "unowned"), change(1, "invalid\0text")] {
                let update = wire::encode_render([change(0, "lost"), bad])
                    .unwrap()
                    .unwrap();
                assert!(adapter.request(&update).is_err());
                assert_eq!(CStr::from_ptr(lv::lv_label_get_text(status)), c"启动 1 次");
            }

            #[cfg(feature = "escope")]
            let revision = escope_lvgl::TreeSource::revision(&adapter);
            let update = wire::encode_render([change(0, "刷新 1 次")])
                .unwrap()
                .unwrap();
            assert!(adapter.request(&update).unwrap().is_empty());
            assert_eq!(CStr::from_ptr(lv::lv_label_get_text(status)), c"刷新 1 次");
            assert_eq!(lv::lv_obj_get_child(mounted, 0), status);
            #[cfg(feature = "escope")]
            let before_refresh = {
                use escope_lvgl::TreeSource;
                let node = adapter.read_node(1).unwrap();
                assert_ne!(node.revision, revision);
                assert_eq!((node.width, node.height), (400, 80));
                (node.revision, node.x, node.y, node.width, node.height)
            };
            lv::lv_obj_update_layout(root.as_ptr());
            assert_eq!(lv::lv_obj_get_x(status), 12);
            assert_eq!(lv::lv_obj_get_width(status), 400);
            #[cfg(feature = "escope")]
            {
                use escope_lvgl::TreeSource;
                let node = adapter.read_node(1).unwrap();
                assert_eq!(node.name, "刷新 1 次");
                assert_eq!(node.kind, "label");
                assert_eq!(
                    before_refresh,
                    (node.revision, node.x, node.y, node.width, node.height)
                );
            }

            click(1);
            assert!(adapter.request(&[wire::UNMOUNT, 0]).is_err());
            assert_eq!(lv::lv_obj_get_child_count(root.as_ptr()), 2);
            assert!(adapter.request(&[wire::UNMOUNT]).unwrap().is_empty());
            assert!(adapter.request(&[wire::UNMOUNT]).is_err());
            assert!(adapter.request(&[POLL_ACTIONS]).is_err());
            assert_eq!(lv::lv_obj_get_child_count(root.as_ptr()), 1);
            assert_eq!(lv::lv_obj_get_child(root.as_ptr(), 0), sibling);
            assert!(
                adapter
                    .request(&[wire::MOUNT, wire::WIDGETS_MAX as u8 + 1])
                    .is_err()
            );
            let full = wire::encode_mount((0..wire::WIDGETS_MAX).map(|_| label())).unwrap();
            assert!(adapter.request(&full).is_err());
            let mut adapter = adapter.with_budget(wire::WIDGETS_MAX);
            adapter.request(&full).unwrap();
            assert!(adapter.request(&[POLL_ACTIONS]).unwrap().is_empty());
            let next_screen = lv::lv_obj_get_child(root.as_ptr(), 1);
            assert_eq!(
                lv::lv_obj_get_child_count(next_screen) as usize,
                wire::WIDGETS_MAX
            );
        }
        assert_eq!(lv::lv_obj_get_child_count(root.as_ptr()), 1);
        lv::lv_display_delete(display);
        lv::lv_deinit();
    }
}
