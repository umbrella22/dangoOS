//! Host-only, synthetic service and touch sequences. Never opens the real album.
#![cfg(test)]
extern crate alloc;
use embedts_device::{Command, Device, Service, Touch};
use embedts_runtime::{instance::Instance, sdk};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    task::Poll,
};

#[allow(
    dead_code,
    unused_imports,
    unused_parens,
    unused_variables,
    non_snake_case,
    while_true
)]
mod photo {
    include!(concat!(env!("OUT_DIR"), "/photo.rs"));
}

#[derive(Default)]
struct Board {
    step: Cell<u32>,
    closed: Cell<u32>,
    messages: RefCell<Vec<String>>,
    requests: RefCell<Vec<(String, Value)>>,
    removed: Cell<bool>,
    deny: bool,
}
impl Device for Board {
    const SERVICES: &'static [Service] = &[Service::Touch];
    async fn touch(&self, _: u32) -> Option<Touch> {
        // Open thumbnail, request delete, cancel, retry and confirm.
        let steps = [[30, 80], [385, 440], [120, 250], [385, 440], [295, 250]];
        let index = self.step.get() as usize;
        let pos = steps[index.min(steps.len() - 1)];
        Some(Touch {
            start: pos,
            end: pos,
            releases: (index + 1).min(steps.len()) as u32,
            ..Touch::default()
        })
    }
}
impl sdk::Host for Board {
    fn print(&self, _: &str) {}
    fn now_ms(&self) -> u64 {
        self.step.get() as u64 * 20
    }
    async fn sleep(&self, ms: u32) -> sdk::Result<()> {
        assert_eq!(ms, 20);
        self.step.set(self.step.get() + 1);
        Ok(())
    }
    fn open(&self) -> sdk::Result<sdk::Info> {
        Ok(sdk::Info {
            f_width: 480.,
            f_height: 480.,
            f_bpp: 16.,
            f_framebuffer_count: 1.,
        })
    }
    fn close(&self) {
        self.closed.set(self.closed.get() + 1);
    }
    fn begin(&self, _: u32) -> sdk::Result<()> {
        Ok(())
    }
    fn draw(&self, _: sdk::Draw) -> sdk::Result<()> {
        Ok(())
    }
    fn text(&self, _: i32, _: i32, text: &str, _: i32, _: u32) -> sdk::Result<()> {
        self.messages.borrow_mut().push(text.into());
        Ok(())
    }
    async fn present(&self) -> sdk::Result<bool> {
        Ok(true)
    }
    async fn request_device(&self, command: Command) -> sdk::Result<sdk::device::Reply> {
        let packet = embedts_device::dispatch(self, command).await.unwrap();
        sdk::device::Reply::decode(command, packet.as_slice())
    }
    async fn request_json(&self, op: &str, args: &str) -> sdk::Result<Value> {
        let args: Value = serde_json::from_str(args).unwrap();
        self.requests.borrow_mut().push((op.into(), args.clone()));
        if op == "app.string_arg" {
            assert_eq!(args, json!(["dir"]));
            return Ok(json!(""));
        }
        if self.deny {
            return Err("unsupported native host operation".into());
        }
        assert_eq!(args[0], "photos");
        match op {
            "photos.list" => Ok(if self.removed.get() {
                json!([])
            } else {
                json!(["nested/test.jpg"])
            }),
            "photos.draw" => {
                assert_eq!(args[1], "nested/test.jpg");
                Ok(json!(true))
            }
            "photos.remove" => {
                assert_eq!(self.step.get(), 4, "cancel must not remove");
                assert_eq!(args, json!(["photos", "nested/test.jpg"]));
                assert!(!self.removed.replace(true));
                Ok(json!(true))
            }
            _ => panic!("unexpected operation {op}"),
        }
    }
}
impl Board {
    fn run(&self) -> Poll<sdk::Result<()>> {
        let ctx = sdk::Context {
            host: self,
            args: &json!({"run_time_ms":1000}),
        };
        let mut instance = Instance::default();
        let result = instance.start(photo::main(&ctx));
        instance.stop();
        assert_eq!(self.closed.get(), 1);
        result
    }
}
#[test]
fn album_preview_cancel_confirm_and_refresh() {
    let board = Board::default();
    assert_eq!(board.run(), Poll::Ready(Ok(())));
    let calls = board.requests.borrow();
    assert_eq!(calls[1], ("photos.list".into(), json!(["photos"])));
    assert_eq!(
        calls[2],
        (
            "photos.draw".into(),
            json!(["photos", "nested/test.jpg", 12, 54, 141, 116])
        )
    );
    assert_eq!(
        calls[3],
        (
            "photos.draw".into(),
            json!(["photos", "nested/test.jpg", 8, 52, 464, 362])
        )
    );
    assert!(board.removed.get());
    assert_eq!(calls.last(), Some(&calls[1]));
    assert!(
        board
            .messages
            .borrow()
            .iter()
            .any(|s| s == "No photos in photos")
    );
}
#[test]
fn refused_operation_closes_the_screen_without_removing_anything() {
    let board = Board {
        deny: true,
        ..Default::default()
    };
    assert_eq!(
        board.run(),
        Poll::Ready(Err("unsupported native host operation".into()))
    );
    assert!(!board.removed.get());
    assert_eq!(board.requests.borrow().len(), 2);
}
