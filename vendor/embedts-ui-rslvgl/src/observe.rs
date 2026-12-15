use super::{Adapter, lv};
use escope_lvgl::TreeSource;
use escope_protocol::{Status, UiNode};

impl Adapter {
    /// Call after external host layout or style changes and before querying the tree.
    pub fn layout_changed(&mut self) {
        if self.revision != 0 {
            self.revision = self.revision.checked_add(1).unwrap_or(0);
        }
    }
}

impl TreeSource for Adapter {
    fn revision(&self) -> u32 {
        self.revision
    }

    fn read_node(&mut self, cursor: u32) -> Result<UiNode<'_>, Status> {
        let screen = self.screen.as_ref().ok_or(Status::InvalidArgument)?;
        let (object, kind, name, parent) = if cursor == 0 {
            (screen.container, "container", "", 0)
        } else {
            let widget = screen
                .widgets
                .get(cursor as usize - 1)
                .ok_or(Status::InvalidArgument)?;
            use super::Kind;
            let kind = match widget.kind {
                Kind::Label => "label",
                Kind::Button => "button",
                Kind::Switch => "switch",
                Kind::Slider => "slider",
                Kind::Progress => "progress",
                Kind::Image => "image",
                Kind::Canvas => "canvas",
                Kind::Icon => "icon",
            };
            (
                widget.object,
                kind,
                widget.text.to_str().map_err(|_| Status::Internal)?,
                1,
            )
        };
        let mut area = lv::lv_area_t {
            x1: 0,
            y1: 0,
            x2: 0,
            y2: 0,
        };
        // SAFETY: the adapter owns the live tree on the host's UI thread.
        let flags = unsafe {
            lv::lv_obj_get_coords(object.as_ptr(), &mut area);
            lv::lv_obj_get_state(object.as_ptr())
        };
        Ok(UiNode {
            revision: self.revision,
            id: cursor.checked_add(1).ok_or(Status::Capacity)?,
            parent,
            kind,
            name,
            x: area.x1,
            y: area.y1,
            width: u32::try_from((i64::from(area.x2) - i64::from(area.x1) + 1).max(0))
                .map_err(|_| Status::Internal)?,
            height: u32::try_from((i64::from(area.y2) - i64::from(area.y1) + 1).max(0))
                .map_err(|_| Status::Internal)?,
            flags,
            next_cursor: ((cursor as usize) < screen.widgets.len()).then(|| cursor + 1),
        })
    }
}
