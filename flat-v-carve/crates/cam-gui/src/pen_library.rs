use super::*;
use cam_core::tool_library::PenPreset;

impl App {
    pub(super) fn pen_library_profiles(&mut self, ui: &mut egui::Ui, tool: &mut LibraryTool) {
        let presets = &mut tool.pen_presets;
        let can_add = presets.len() < cam_core::tool_library::MAX_PRESETS_PER_TOOL;
        let current = self
            .document
            .as_ref()
            .and_then(|doc| crate::plot::settings(&doc.job, &doc.raw.operation));
        let mut add = None;
        ui.horizontal_wrapped(|ui| {
            if button(ui, "New pen profile", can_add).clicked() {
                add = Some(PenPreset {
                    id: String::new(),
                    name: "New pen profile".into(),
                    draw_feed_mm_min: None,
                    lower_feed_mm_min: None,
                    compression_mm: 0.,
                });
            }
            if button(ui, "Capture pen settings", can_add && current.is_some()).clicked()
                && let Some(s) = current
            {
                add = Some(PenPreset {
                    id: String::new(),
                    name: "Captured pen settings".into(),
                    draw_feed_mm_min: s.draw_feed_mm_min,
                    lower_feed_mm_min: s.lower_feed_mm_min,
                    compression_mm: s.compression_mm,
                });
            }
            if let Some(index) = presets.iter().position(|p| p.id == self.resources.preset) {
                if button(ui, "Duplicate pen profile", can_add).clicked() {
                    let mut copy = presets[index].clone();
                    copy.name.push_str(" copy");
                    add = Some(copy);
                }
                if index != 0 && button(ui, "Make default", true).clicked() {
                    presets[..=index].rotate_right(1);
                    self.resources.dirty = true;
                }
            }
        });
        if let Some(mut profile) = add {
            profile.id = unique("profile", presets.iter().map(|p| p.id.clone()));
            self.resources.preset = profile.id.clone();
            presets.push(profile);
            self.resources.dirty = true;
        }

        let Some(default) = presets.first() else {
            ui.small("Add a profile to fill in feeds and compression when choosing this pen.");
            return;
        };
        ui.small(format!("Default for new assignments · {}", default.name));
        if let Some(p) = presets.iter_mut().find(|p| p.id == self.resources.preset) {
            let key = format!("{}/{}", tool.id, p.id);
            ui.push_id(&key, |ui| {
                self.resources.dirty |= text(ui, "Profile name", &mut p.name);
                number(
                    ui,
                    "Profile drawing feed",
                    &format!("{key}/draw"),
                    &mut p.draw_feed_mm_min,
                    false,
                    &mut self.resources,
                );
                number(
                    ui,
                    "Profile lowering feed",
                    &format!("{key}/lower"),
                    &mut p.lower_feed_mm_min,
                    false,
                    &mut self.resources,
                );
                required(
                    ui,
                    "Profile compression",
                    &format!("{key}/compression"),
                    &mut p.compression_mm,
                    &mut self.resources,
                );
                if p.draw_feed_mm_min.is_none() || p.lower_feed_mm_min.is_none() {
                    ui.small(
                        "Fill in missing feeds here or in the plot operation before generating.",
                    );
                }
            });
        }
    }
}
