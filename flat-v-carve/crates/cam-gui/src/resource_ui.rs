use super::*;
#[path = "job_tools_page.rs"]
mod job_tools_page;
#[path = "knife_library.rs"]
mod knife_library;
#[path = "library_modal.rs"]
mod library_modal;
#[path = "library_profiles.rs"]
mod library_profiles;
#[path = "pen_library.rs"]
mod pen_library;
use crate::resources::{Catalog, ResourceCommand as R, StoredCatalog};
use cam_core::{
    project::v5::resources::{self as core, AssignmentRole as Role},
    tool_library::{CuttingPreset, LibraryGeometry, LibraryTool},
};

fn unique(base: &str, used: impl Iterator<Item = String>) -> String {
    let used: std::collections::BTreeSet<_> = used.collect();
    (1..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !used.contains(id))
        .unwrap()
}
fn text(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        let label_width = (ui.available_width() * 0.46).clamp(85., 170.);
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 28.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add(egui::Label::new(field_label(label)).truncate())
                    .on_hover_text(field_label(label));
                help::icon(ui, label);
            },
        );
        let r = ui.add_sized(
            [ui.available_width(), 28.],
            egui::TextEdit::singleline(value).char_limit(1000),
        );
        observe_control(label, r.rect);
        r.changed()
    })
    .inner
}
fn field_label(label: &str) -> &str {
    let short = label
        .strip_prefix("Library ")
        .or_else(|| label.strip_prefix("Copied "))
        .or_else(|| label.strip_prefix("Profile "))
        .unwrap_or(label);
    match short {
        "tool name" | "name" => "Name",
        "diameter" => "Diameter (mm)",
        "cutting length" => "Cutting length (mm)",
        "V-bit angle" => "Included angle (°)",
        "tip diameter" => "Tip diameter (mm)",
        "cutting diameter" => "Cutting diameter (mm)",
        "cutting height" => "Cutting height (mm)",
        "shaft diameter" => "Shaft diameter (mm)",
        "stickout" => "Stickout (mm)",
        "blade offset" => "Blade offset (mm)",
        "cut depth" => "Cut depth (mm)",
        "plunge" => "Can plunge",
        "ramp" => "Can ramp",
        "rotation" => "Rotation",
        "material" => "Material",
        "machine context" => "Machine context",
        "spindle RPM" => "Spindle (RPM)",
        "cutting feed" => "Cut feed (mm/min)",
        "plunge feed" => "Plunge (mm/min)",
        "drawing feed" => "Draw XY (mm/min)",
        "lowering feed" => "Lower Z (mm/min)",
        "compression" => "Compression (mm)",
        "stepdown" => "Stepdown (mm)",
        "stepover" => "Stepover (mm)",
        "New machine ID" => "Machine name / ID",
        "Contract reference" => "Tool-change notes / reference",
        "Configuration clearance" => "Clearance (mm)",
        "Configuration precision" => "Output precision (decimals)",
        "Configuration spinup seconds" => "Spindle spin-up (s)",
        "Configuration blend tolerance" => "Blend tolerance · G64 P (mm)",
        "Configuration naive CAM tolerance" => "Line simplification · G64 Q (mm)",
        "Job work offset" => "Work offset",
        "Job compensation" => "Compensation",
        "Job coolant" => "Coolant",
        "Job path control" => "Path control",
        _ => short,
    }
}

fn section(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    title: &str,
    open: bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    ui.separator();
    let r = egui::CollapsingHeader::new(RichText::new(title).size(14.).strong())
        .id_salt(id)
        .default_open(open)
        .show(ui, |ui| {
            ui.add_space(6.);
            contents(ui);
        });
    observe_control(title, r.header_response.rect);
    ui.add_space(4.);
}

fn select<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: &[(&str, T)],
) -> bool {
    let before = value.clone();
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(field_label(label)).truncate())
            .on_hover_text(field_label(label));
        help::icon(ui, label);
        let name = options
            .iter()
            .find(|(_, v)| v == value)
            .map(|(name, _)| *name)
            .unwrap_or("Unset");
        let r = egui::ComboBox::from_id_salt(label)
            .selected_text(name)
            .width(ui.available_width().max(55.))
            .show_ui(ui, |ui| {
                for (name, v) in options {
                    let r = ui.selectable_value(value, v.clone(), *name);
                    observe_control(&format!("{label} {name}"), r.rect);
                }
            });
        observe_control(label, r.response.rect);
    });
    before != *value
}
fn grbl_tool_change(ui: &mut egui::Ui, mode: &mut cam_core::post::machine::GrblToolChange) -> bool {
    use cam_core::post::machine::GrblToolChange;
    let changed = select(
        ui,
        "Tool changes",
        mode,
        &[
            ("Separate files (ZIP)", GrblToolChange::SeparateFiles),
            ("FluidNC M6 (one .nc)", GrblToolChange::FluidNcM6),
        ],
    );
    if mode.separate_files() {
        ui.small("Fit the named tool and touch off Z before each file.");
    } else {
        ui.small("Use one FluidNC spindle with a parking-only m6_macro. The program pauses with M0. Each tool must preserve work Z.");
    }
    changed
}

fn number(
    ui: &mut egui::Ui,
    label: &str,
    key: &str,
    value: &mut Option<f64>,
    required: bool,
    editor: &mut crate::resources::Editor,
) {
    let mut raw = editor
        .raw
        .get(key)
        .cloned()
        .unwrap_or_else(|| value.map(|v| v.to_string()).unwrap_or_default());
    if text(ui, label, &mut raw) {
        editor.dirty = true;
        editor.raw.insert(key.into(), raw.clone());
        match Draft::parse(&raw) {
            Ok(v) if !required || v.is_some() => {
                *value = v;
                editor.invalid.remove(key);
            }
            _ => {
                editor.invalid.insert(key.into());
            }
        }
    }
    if editor.invalid.contains(key) {
        ui.colored_label(Color32::DARK_RED, "Complete this numeric value");
    }
}
fn required(
    ui: &mut egui::Ui,
    label: &str,
    key: &str,
    value: &mut f64,
    editor: &mut crate::resources::Editor,
) {
    let mut optional = Some(*value);
    number(ui, label, key, &mut optional, true, editor);
    if let Some(v) = optional {
        *value = v;
    }
}
fn tool_form(
    ui: &mut egui::Ui,
    tool: &mut LibraryTool,
    e: &mut crate::resources::Editor,
    prefix: &str,
) {
    e.dirty |= text(ui, &format!("{prefix} tool name"), &mut tool.name);
    if matches!(tool.geometry, LibraryGeometry::Pen) {
        ui.small(
            "Include the ink color and tip size in the name. FluidNC displays it at tool changes.",
        );
        return;
    }
    let key = tool.id.clone();
    ui.columns(2, |cols| match &mut tool.geometry {
        LibraryGeometry::Pen => unreachable!(),
        LibraryGeometry::Endmill(g) => {
            required(
                &mut cols[0],
                &format!("{prefix} diameter"),
                &format!("{key}/diameter"),
                &mut g.diameter_mm,
                e,
            );
            required(
                &mut cols[1],
                &format!("{prefix} cutting length"),
                &format!("{key}/length"),
                &mut g.cutting_length_mm,
                e,
            );
        }
        LibraryGeometry::Vbit(g) => {
            required(
                &mut cols[0],
                &format!("{prefix} V-bit angle"),
                &format!("{key}/angle"),
                &mut g.included_angle_deg,
                e,
            );
            required(
                &mut cols[1],
                &format!("{prefix} tip diameter"),
                &format!("{key}/tip"),
                &mut g.tip_diameter_mm,
                e,
            );
            required(
                &mut cols[0],
                &format!("{prefix} cutting diameter"),
                &format!("{key}/diameter"),
                &mut g.max_cutting_diameter_mm,
                e,
            );
            required(
                &mut cols[1],
                &format!("{prefix} cutting height"),
                &format!("{key}/height"),
                &mut g.cutting_height_mm,
                e,
            );
        }
        LibraryGeometry::DragKnife(g) => {
            required(
                &mut cols[0],
                &format!("{prefix} blade offset"),
                &format!("{key}/offset"),
                &mut g.blade_offset_mm,
                e,
            );
            required(
                &mut cols[1],
                &format!("{prefix} cut depth"),
                &format!("{key}/depth"),
                &mut g.max_cut_depth_mm,
                e,
            );
        }
        LibraryGeometry::Drill(g) => {
            required(
                &mut cols[0],
                &format!("{prefix} diameter"),
                &format!("{key}/diameter"),
                &mut g.diameter_mm,
                e,
            );
            required(
                &mut cols[1],
                &format!("{prefix} tip angle"),
                &format!("{key}/angle"),
                &mut g.tip_angle_deg,
                e,
            );
            required(
                &mut cols[0],
                &format!("{prefix} cutting length"),
                &format!("{key}/length"),
                &mut g.cutting_length_mm,
                e,
            );
        }
    });
    // How the cutter is held: the shaft above it and how far it sticks out of
    // the holder. Both optional — the simulation draws what a tool states and
    // nothing where it states nothing.
    ui.columns(2, |cols| {
        number(
            &mut cols[0],
            &format!("{prefix} shaft diameter"),
            &format!("{key}/shaft"),
            &mut tool.assembly.shaft_diameter_mm,
            false,
            e,
        );
        number(
            &mut cols[1],
            &format!("{prefix} stickout"),
            &format!("{key}/stickout"),
            &mut tool.assembly.stickout_mm,
            false,
            e,
        );
    });
    if !matches!(tool.geometry, LibraryGeometry::DragKnife(_)) {
        ui.columns(if prefix == "Library" { 3 } else { 2 }, |cols| {
            e.dirty |= select(
                &mut cols[0],
                &format!("{prefix} plunge"),
                &mut tool.plunge_capable,
                &[("Unset", None), ("Yes", Some(true)), ("No", Some(false))],
            );
            e.dirty |= select(
                &mut cols[1],
                &format!("{prefix} ramp"),
                &mut tool.ramp_capable,
                &[("Unset", None), ("Yes", Some(true)), ("No", Some(false))],
            );
            if prefix == "Library" {
                use cam_core::project::SpindleDirection::{Clockwise, Counterclockwise};
                e.dirty |= select(
                    &mut cols[2],
                    &format!("{prefix} rotation"),
                    &mut tool.spindle_direction,
                    &[
                        ("Unset", None),
                        ("CW", Some(Clockwise)),
                        ("CCW", Some(Counterclockwise)),
                    ],
                );
            }
        });
    }
    if let LibraryGeometry::Endmill(g) = &mut tool.geometry
        && let Some(plunge) = tool.plunge_capable
    {
        g.plunge_capable = plunge;
    }
}
fn preset_form(
    ui: &mut egui::Ui,
    tool: &str,
    preset: &mut CuttingPreset,
    e: &mut crate::resources::Editor,
) {
    e.dirty |= text(ui, "Profile name", &mut preset.name);
    let mut fields = [
        ("Profile spindle RPM", "rpm", &mut preset.spindle_rpm),
        (
            "Profile cutting feed",
            "feed",
            &mut preset.cutting_feed_mm_min,
        ),
        (
            "Profile plunge feed",
            "plunge",
            &mut preset.plunge_feed_mm_min,
        ),
        ("Profile stepdown", "stepdown", &mut preset.max_stepdown_mm),
        ("Profile stepover", "stepover", &mut preset.stepover_mm),
    ];
    for row in fields.chunks_mut(2) {
        ui.columns(2, |cols| {
            for (i, (label, field, value)) in row.iter_mut().enumerate() {
                number(
                    &mut cols[i],
                    label,
                    &format!("{tool}/{}/{field}", preset.id),
                    value,
                    false,
                    e,
                );
            }
        });
    }
}
impl App {
    pub(super) fn resource_stamp(&self) -> String {
        crate::compute::hash(
            &serde_json::to_vec(&(&self.resources.draft, &self.resources.raw)).unwrap(),
        )
    }
    pub(super) fn resource_command(&mut self, action: R, ctx: &egui::Context) {
        if let Some(doc) = &self.document {
            self.submit(
                Command::Resource {
                    job: doc.job.to_json().unwrap(),
                    action: Box::new(action),
                },
                ctx,
            );
        }
    }
    pub(super) fn request_resources(&mut self, intent: ResourceIntent, ctx: &egui::Context) {
        if self.resources.busy {
            return;
        }
        self.resources.error = None;
        let save = if matches!(intent, ResourceIntent::Save) {
            if !self.resources.invalid.is_empty() {
                self.resources.status = "Complete partial library fields before Save.".into();
                self.resources.error = Some(self.resources.status.clone());
                return;
            }
            if let Err(e) = self.resources.draft.validate() {
                self.resources.status = e.clone();
                self.resources.error = Some(e);
                return;
            }
            Some((
                self.resources.base.as_ref().map(|s| s.revision),
                self.resources.draft.clone(),
            ))
        } else {
            None
        };
        let id = self.id();
        self.resource_request = Some((id, intent));
        self.resources.busy = true;
        self.port.resources(id, save, ctx.clone());
    }
    pub(super) fn accept_resources(
        &mut self,
        id: u64,
        result: Result<Option<StoredCatalog>, String>,
    ) {
        let Some((expected, intent)) = self.resource_request else {
            return;
        };
        if expected != id {
            return;
        }
        self.resource_request = None;
        self.resources.busy = false;
        let result = result.and_then(|s| {
            if let Some(stored) = &s {
                stored.validate()?;
            }
            Ok(s)
        });
        match result {
            Err(e) => {
                self.resources.status = format!("{e} Your library edits are preserved.");
                self.resources.error = Some(self.resources.status.clone());
            }
            Ok(stored) if matches!(intent, ResourceIntent::Compare) => {
                self.resources.error = None;
                self.resources.conflict = stored;
                self.resources.status =
                    "Stored revision loaded for comparison; your edits are unchanged.".into();
            }
            Ok(stored) => {
                self.resources.error = None;
                if let Some(s) = &stored {
                    self.resources.draft = s.snapshot.clone();
                }
                self.resources.base = stored;
                self.resources.ready = true;
                self.resources.dirty = false;
                self.resources.raw.clear();
                self.resources.invalid.clear();
                self.resources.conflict = None;
                self.resources.status = if matches!(intent, ResourceIntent::Save) {
                    "Library saved. Jobs keep their existing copies."
                } else {
                    "Local library loaded."
                }
                .into();
            }
        }
    }
    pub(super) fn import_resources(&mut self, json: &str) {
        match Catalog::decode(json) {
            Ok(mut catalog) => {
                self.resources.error = None;
                // Imported content is only a buffer until explicit conditional Save.
                catalog.library.revision = self.resources.base.as_ref().map_or(0, |s| s.revision);
                self.resources.draft = catalog;
                self.resources.dirty = true;
                self.resources.raw.clear();
                self.resources.invalid.clear();
                self.resources.status =
                    "Imported into the edit buffer. Review and Save library explicitly.".into();
            }
            Err(e) => {
                self.resources.status = e.clone();
                self.resources.error = Some(e);
            }
        }
    }
    pub(super) fn import_machine(&mut self, json: &str) {
        match cam_core::post::machine::MachineProfile::from_json(json) {
            Ok(mut machine) => {
                self.resources.error = None;
                if self
                    .resources
                    .draft
                    .machines
                    .iter()
                    .any(|m| m.id() == machine.id())
                {
                    machine.set_id(unique(
                        "machine",
                        self.resources
                            .draft
                            .machines
                            .iter()
                            .map(|m| m.id().to_owned()),
                    ));
                }
                self.resources.machine = machine.id().to_owned();
                self.resources.draft.machines.push(machine);
                self.resources.dirty = true;
                self.resources.status =
                    "Machine imported into library buffer. Review and Save library.".into();
            }
            Err(e) => {
                self.resources.status = e.to_string();
                self.resources.error = Some(e.to_string());
            }
        }
    }
    pub(super) fn resource_windows(&mut self, ctx: &egui::Context) {
        match self.operation_kind() {
            Some(OperationKind::DragKnife) => self.resources.role = Role::Knife,
            Some(OperationKind::CenterlinePlot) => self.resources.role = Role::Pen,
            Some(OperationKind::Drill) => self.resources.role = Role::Drill,
            Some(OperationKind::Face | OperationKind::Profile) => {
                self.resources.role = Role::Milling
            }
            Some(OperationKind::FlatVcarve)
                if matches!(
                    self.resources.role,
                    Role::Knife | Role::Milling | Role::Drill | Role::Pen
                ) =>
            {
                self.resources.role = Role::Endmill
            }
            _ => {}
        }
        if self.library_open() {
            self.library_window(ctx);
        }
        if self.resource_page == Some(ResourcePage::JobTools) {
            self.job_tools_window(ctx);
        }
    }
    fn library_tools(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(index) = self
            .resources
            .draft
            .library
            .tools
            .iter()
            .position(|t| t.id == self.resources.tool)
        else {
            return;
        };
        let mut tool = self.resources.draft.library.tools[index].clone();
        let pen = matches!(tool.geometry, LibraryGeometry::Pen);
        if pen {
            ui.strong("Pen · Centerline Plot");
            tool_form(ui, &mut tool, &mut self.resources, "Library");
        } else {
            section(
                ui,
                (tool.id.clone(), "geometry"),
                "Geometry & capabilities",
                true,
                |ui| {
                    if ui.available_width() >= 680. {
                        ui.horizontal_top(|ui| {
                            crate::tool_diagram::show(ui, &tool);
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width());
                                tool_form(ui, &mut tool, &mut self.resources, "Library");
                            });
                        });
                    } else {
                        tool_form(ui, &mut tool, &mut self.resources, "Library");
                        egui::CollapsingHeader::new("Geometry diagram")
                            .show(ui, |ui| crate::tool_diagram::show(ui, &tool));
                    }
                },
            );
        }
        let reviewed = self
            .resources
            .base
            .as_ref()
            .filter(|_| !self.resources.dirty && self.resources.invalid.is_empty())
            .map(|s| s.snapshot.clone());
        section(
            ui,
            (tool.id.clone(), "profiles"),
            if pen {
                "Pen profiles"
            } else {
                "Cutting profiles"
            },
            true,
            |ui| {
                self.library_profiles(ui, &mut tool);
            },
        );
        self.resources.draft.library.tools[index] = tool;
        section(
            ui,
            ("library-job-assignment", self.resources.role == Role::Vbit),
            "Applied job values",
            false,
            |ui| {
                if let Some(doc) = &self.document {
                    let Some(status) = core::assignment_statuses(&doc.job).into_iter().find(|s| {
                        s.role == self.resources.role && s.operation_id == doc.raw.operation
                    }) else {
                        ui.small("Choose an operation to inspect its assignment.");
                        return;
                    };
                    ui.label(format!(
                        "Selected assignment: {:?} · {:?}",
                        status.role, status.status
                    ));
                    if let Some(applied) = status.applied {
                        ui.small(format!(
                            "{} · copied revision {}",
                            applied.name_at_application, applied.revision_at_application
                        ));
                    }
                    let operation = status.operation_id.clone();
                    ui.horizontal_wrapped(|ui| {
                        if button(
                            ui,
                            "Reset assignment overrides",
                            status.status != core::ProfileStatus::Custom && self.active.is_none(),
                        )
                        .clicked()
                        {
                            self.resource_command(
                                R::Reset {
                                    operation: operation.clone(),
                                    role: self.resources.role,
                                },
                                ctx,
                            );
                        }
                        if button(
                            ui,
                            "Reapply reviewed profile",
                            reviewed.is_some()
                                && self.active.is_none()
                                && status.status != core::ProfileStatus::Custom,
                        )
                        .clicked()
                        {
                            self.resource_command(
                                R::Reapply {
                                    operation,
                                    role: self.resources.role,
                                    catalog: reviewed.unwrap(),
                                },
                                ctx,
                            );
                        }
                    });
                }
            },
        );
    }
    fn resource_role(&mut self, ui: &mut egui::Ui) {
        if self
            .document
            .as_ref()
            .is_none_or(|d| d.active_operation().is_none())
        {
            ui.small("No operation selected. Library and job geometry remain editable.");
            return;
        }
        let target = self
            .document
            .as_ref()
            .and_then(|d| {
                d.job
                    .operations
                    .iter()
                    .enumerate()
                    .find(|(_, op)| op.id == d.raw.operation)
                    .map(|(i, op)| format!("{:02} · {}", i + 1, op.name))
            })
            .unwrap_or_default();
        if self.operation_kind() == Some(OperationKind::CenterlinePlot) {
            self.resources.role = Role::Pen;
            ui.label(format!("{target} · Pen"));
            return;
        }
        if self
            .document
            .as_ref()
            .is_some_and(|d| crate::knife::settings_in(&d.job, &d.raw.operation).is_some())
        {
            self.resources.role = Role::Knife;
            ui.label(format!("{target} · Knife assignment"));
            return;
        }
        // A Face or Profile operation has one milling assignment, so there is
        // no rough/finish choice to make for it.
        if self.document.as_ref().is_some_and(|d| {
            matches!(
                crate::session::kind(&d.job, &d.raw.operation),
                Some(crate::session::OperationKind::Face | crate::session::OperationKind::Profile)
            )
        }) {
            self.resources.role = Role::Milling;
            ui.label(format!("{target} · Milling assignment"));
            return;
        }
        ui.horizontal(|ui| {
            ui.add_sized([150., 28.], egui::Label::new(&target).truncate())
                .on_hover_text(format!("Apply to {target}"));
            for (label, role) in [
                ("Roughing assignment", Role::Endmill),
                ("Finishing assignment", Role::Vbit),
            ] {
                let r = ui.selectable_value(&mut self.resources.role, role, label);
                observe_control(label, r.rect);
            }
        });
    }
}

fn machine_form(
    ui: &mut egui::Ui,
    m: &mut cam_core::post::sequence::SequenceProfile,
    e: &mut crate::resources::Editor,
) {
    use cam_core::post::{Coolant, LengthCompensation, M6Return, PathControl};
    let key = format!("machine/{}", m.id);
    section(ui, (&key, "general"), "General", true, |ui| {
        ui.columns(2, |cols| {
            e.dirty |= select(
                &mut cols[0],
                "Work offset",
                &mut m.work_offset,
                &[
                    ("G54", "G54".into()),
                    ("G55", "G55".into()),
                    ("G56", "G56".into()),
                    ("G57", "G57".into()),
                    ("G58", "G58".into()),
                    ("G59", "G59".into()),
                    ("G59.1", "G59.1".into()),
                    ("G59.2", "G59.2".into()),
                    ("G59.3", "G59.3".into()),
                ],
            );
            required(
                &mut cols[1],
                "Configuration clearance",
                &format!("{key}/clearance"),
                &mut m.clearance_z_mm,
                e,
            );
        });
        ui.columns(2, |cols| {
            let mut precision = m.decimal_places as f64;
            required(
                &mut cols[0],
                "Configuration precision",
                &format!("{key}/precision"),
                &mut precision,
                e,
            );
            if precision.fract() == 0. && (0.0..=9.).contains(&precision) {
                m.decimal_places = precision as usize;
            } else {
                e.invalid.insert(format!("{key}/precision"));
            }
            required(
                &mut cols[1],
                "Configuration spinup seconds",
                &format!("{key}/spinup"),
                &mut m.spindle_spinup_seconds,
                e,
            );
        });
        // Optional: a program does not need it (G0 carries no feed), but the
        // simulation times rapid moves with it, and says so when a machine
        // states none. Leaving it empty is a valid machine, not an error.
        number(
            ui,
            "Configuration rapid rate (mm/min)",
            &format!("{key}/rapid"),
            &mut m.rapid_rate_mm_min,
            false,
            e,
        );
        // The holder this machine uses. Optional, display/check input only: the
        // simulation draws it and warns when it would hit the job. The catalogue
        // covers the ER collet series, plus one cylinder the machine states
        // itself for anything else.
        let holder_choices = || {
            std::iter::once(("Not stated".to_string(), None))
                .chain(cam_core::post::CATALOGUE.iter().map(|entry| {
                    (
                        entry.label.to_string(),
                        Some(cam_core::post::HolderSelection::catalogue(entry.id)),
                    )
                }))
                .chain(std::iter::once((
                    "Custom cylinder".to_string(),
                    Some(cam_core::post::HolderSelection {
                        id: "custom".into(),
                        segments: Vec::new(),
                    }),
                )))
                .collect::<Vec<_>>()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(field_label("Configuration holder"));
            help::icon(ui, "Configuration holder");
            let current = m.holder.as_ref().map(|holder| holder.id.clone());
            for (label, value) in holder_choices() {
                let selected = value.as_ref().map(|holder| holder.id.clone()) == current;
                let response = ui.selectable_label(selected, &label);
                observe_control(&format!("Configuration holder {label}"), response.rect);
                if response.clicked() {
                    // Choosing the custom holder again keeps the numbers it was
                    // given; choosing a catalogued one replaces the body.
                    m.holder = match value {
                        Some(custom)
                            if custom.id == "custom"
                                && m.holder
                                    .as_ref()
                                    .is_some_and(|holder| holder.id == "custom") =>
                        {
                            m.holder.clone()
                        }
                        other => other,
                    };
                }
            }
        });
        // A holder that is not in the catalogue: one cylinder, in the machine's
        // own words. Nothing is drawn and nothing is checked until both numbers
        // are given — an estimate that was never stated is not an estimate.
        if m.holder
            .as_ref()
            .is_some_and(|holder| holder.id == "custom")
        {
            let holder = m.holder.as_mut().expect("just checked");
            let mut diameter = holder
                .segments
                .first()
                .map(|segment| segment.lower_diameter_mm);
            let mut height = holder.segments.first().map(|segment| segment.height_mm);
            ui.columns(2, |cols| {
                number(
                    &mut cols[0],
                    "Configuration holder diameter",
                    &format!("{key}/holder-diameter"),
                    &mut diameter,
                    false,
                    e,
                );
                number(
                    &mut cols[1],
                    "Configuration holder height",
                    &format!("{key}/holder-height"),
                    &mut height,
                    false,
                    e,
                );
            });
            holder.segments = match (diameter, height) {
                (Some(diameter), Some(height)) if diameter > 0. && height > 0. => {
                    vec![cam_core::post::HolderSegment {
                        height_mm: height,
                        lower_diameter_mm: diameter,
                        upper_diameter_mm: diameter,
                    }]
                }
                _ => Vec::new(),
            };
        }
    });
    section(
        ui,
        (&key, "tool-change"),
        "Tool change & compensation",
        true,
        |ui| {
            let compensation_changed = select(
                ui,
                "Length compensation",
                &mut m.length_compensation,
                &[
                    ("Macro managed", LengthCompensation::MacroManaged),
                    ("Tool table", LengthCompensation::ToolTable),
                ],
            );
            e.dirty |= compensation_changed;
            if compensation_changed && m.length_compensation == LengthCompensation::MacroManaged {
                for row in &mut m.tools {
                    row.length_offset_number = None;
                    e.raw.remove(&format!("{key}/H/{}", row.tool_id));
                    e.invalid.remove(&format!("{key}/H/{}", row.tool_id));
                }
            }

            if m.m6.reviewed
                && m.m6.preserves_work_datum
                && m.m6.local_offsets_unused
                && m.m6.tool_offsets_z_only
                && !m.m6.reference.trim().is_empty()
            {
                ui.colored_label(Color32::from_rgb(38, 125, 90), "Reviewed");
            }
            help::label(ui, "M6 contract");
            ui.label("Tool-change behavior: describe what your controller or manual change procedure guarantees after changing and compensating the tool.");
            ui.small("Reference = your notes, manual section, or macro filename/revision. Review the guarantees below against that procedure.");
            e.dirty |= text(ui, "Contract reference", &mut m.m6.reference);
            for (label, value) in [
                ("Contract reviewed", &mut m.m6.reviewed),
                ("Preserves work datum", &mut m.m6.preserves_work_datum),
                ("Local offsets unused", &mut m.m6.local_offsets_unused),
                ("Z-only tool offsets", &mut m.m6.tool_offsets_z_only),
            ] {
                e.dirty |= ui
                    .horizontal(|ui| {
                        let r = ui.checkbox(value, label);
                        observe_control(label, r.rect);
                        help::icon(ui, label);
                        r.changed()
                    })
                    .inner;
            }
            let mut mode = match m.m6.return_position {
                M6Return::CallerPosition => 0,
                M6Return::FixedPosition { .. } => 1,
                M6Return::SafeRetract { .. } => 2,
            };
            if select(
                ui,
                "M6 return",
                &mut mode,
                &[("Caller", 0), ("Fixed", 1), ("Safe retract", 2)],
            ) {
                m.m6.return_position = match mode {
                    0 => M6Return::CallerPosition,
                    1 => M6Return::FixedPosition {
                        position_mm: cam_core::motion::Position {
                            x: 0.,
                            y: 0.,
                            z: 0.,
                        },
                    },
                    _ => M6Return::SafeRetract {
                        z_mm: 0.,
                        transit_xy_mm: cam_core::geometry::Point::new(0., 0.),
                    },
                };
                e.dirty = true;
            }
            match &mut m.m6.return_position {
                M6Return::CallerPosition => {}
                M6Return::FixedPosition { position_mm: p } => {
                    for (label, field, v) in [
                        ("M6 fixed X", "return-x", &mut p.x),
                        ("M6 fixed Y", "return-y", &mut p.y),
                        ("M6 fixed Z", "return-z", &mut p.z),
                    ] {
                        required(ui, label, &format!("{key}/{field}"), v, e);
                    }
                }
                M6Return::SafeRetract {
                    z_mm,
                    transit_xy_mm: p,
                } => {
                    for (label, field, v) in [
                        ("M6 retract Z", "return-z", z_mm),
                        ("M6 transit X", "return-x", &mut p.x),
                        ("M6 transit Y", "return-y", &mut p.y),
                    ] {
                        required(ui, label, &format!("{key}/{field}"), v, e);
                    }
                }
            }
        },
    );
    section(ui, (&key, "motion"), "Motion & coolant", false, |ui| {
        e.dirty |= select(
            ui,
            "Coolant",
            &mut m.coolant,
            &[
                ("Off", Coolant::Off),
                ("Flood", Coolant::Flood),
                ("Mist", Coolant::Mist),
            ],
        );
        let mut blend = matches!(m.path_control, PathControl::Blend { .. });
        if select(
            ui,
            "Path control",
            &mut blend,
            &[("Exact path", false), ("Blend", true)],
        ) {
            m.path_control = if blend {
                PathControl::Blend {
                    tolerance_mm: 0.,
                    naive_cam_tolerance_mm: None,
                }
            } else {
                PathControl::ExactPath
            };
            e.dirty = true;
        }
        if let PathControl::Blend {
            tolerance_mm,
            naive_cam_tolerance_mm,
        } = &mut m.path_control
        {
            required(
                ui,
                "Configuration blend tolerance",
                &format!("{key}/blend"),
                tolerance_mm,
                e,
            );
            number(
                ui,
                "Configuration naive CAM tolerance",
                &format!("{key}/naive"),
                naive_cam_tolerance_mm,
                false,
                e,
            );
        }
    });
    section(
        ui,
        (&key, "advanced"),
        "Program start & tool mappings",
        false,
        |ui| {
            let mut startup = m.program_start_position_mm.is_some();
            if ui
                .horizontal(|ui| {
                    let r = ui.checkbox(&mut startup, "Explicit program start position");
                    observe_control("Explicit program start position", r.rect);
                    help::icon(ui, "Explicit program start position");
                    r.changed()
                })
                .inner
            {
                m.program_start_position_mm = startup.then_some(cam_core::motion::Position {
                    x: 0.,
                    y: 0.,
                    z: 0.,
                });
                e.dirty = true;
            }
            if let Some(p) = &mut m.program_start_position_mm {
                for (label, field, v) in [
                    ("Program start X", "start-x", &mut p.x),
                    ("Program start Y", "start-y", &mut p.y),
                    ("Program start Z", "start-z", &mut p.z),
                ] {
                    required(ui, label, &format!("{key}/{field}"), v, e);
                }
            }

            ui.small("Mappings below identify job tool IDs explicitly. Only existing IDs are copied when applied.");
            for row in &mut m.tools {
                ui.label(format!("Mapping {}", row.tool_id));
                let mut t = Some(row.tool_number as f64);
                let mut h = row.length_offset_number.map(|v| v as f64);
                number(
                    ui,
                    &format!("Configuration T {}", row.tool_id),
                    &format!("{key}/T/{}", row.tool_id),
                    &mut t,
                    true,
                    e,
                );
                if m.length_compensation == LengthCompensation::ToolTable {
                    number(
                        ui,
                        &format!("Configuration H {}", row.tool_id),
                        &format!("{key}/H/{}", row.tool_id),
                        &mut h,
                        false,
                        e,
                    );
                }
                if let Some(t) = t {
                    if t.fract() == 0. && t > 0. && t <= u32::MAX as f64 {
                        row.tool_number = t as u32;
                    } else {
                        e.invalid.insert(format!("{key}/T/{}", row.tool_id));
                    }
                }
                if h.is_none_or(|h| h.fract() == 0. && h >= 0. && h <= u32::MAX as f64) {
                    row.length_offset_number = h.map(|h| h as u32);
                } else {
                    e.invalid.insert(format!("{key}/H/{}", row.tool_id));
                }
            }
            if m.tools.is_empty() {
                ui.small("Set tool numbers for the job's selected cutters in the job Machine panel after applying this profile.");
            }
        },
    );
}
impl App {
    fn library_machines(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let Some(index) = self
            .resources
            .draft
            .machines
            .iter()
            .position(|m| m.id() == self.resources.machine)
        else {
            return;
        };
        let mut machine = self.resources.draft.machines[index].clone();
        match &mut machine {
            cam_core::post::machine::MachineProfile::LinuxCnc(p) => {
                machine_form(ui, p, &mut self.resources)
            }
            cam_core::post::machine::MachineProfile::Grbl(p) => {
                let key = format!("machine/{}", p.id);
                ui.heading("Grbl 1.1");
                self.resources.dirty |= ui
                    .checkbox(
                        &mut p.counterclockwise_spindle,
                        "Spindle supports counterclockwise rotation",
                    )
                    .changed();
                self.resources.dirty |= select(
                    ui,
                    "Work offset",
                    &mut p.work_offset,
                    &["G54", "G55", "G56", "G57", "G58", "G59"].map(|s| (s, s.to_owned())),
                );
                required(
                    ui,
                    "Configuration clearance",
                    &format!("{key}/clearance"),
                    &mut p.clearance_z_mm,
                    &mut self.resources,
                );
                let mut places = p.decimal_places as u32;
                ui.horizontal(|ui| {
                    ui.label("Decimal places");
                    self.resources.dirty |= ui
                        .add(egui::DragValue::new(&mut places).range(0..=9))
                        .changed();
                });
                p.decimal_places = places as usize;
                required(
                    ui,
                    "Configuration spinup seconds",
                    &format!("{key}/spinup"),
                    &mut p.spindle_spinup_seconds,
                    &mut self.resources,
                );
                self.resources.dirty |= select(
                    ui,
                    "Coolant",
                    &mut p.coolant,
                    &[
                        ("Off", cam_core::post::Coolant::Off),
                        ("Flood", cam_core::post::Coolant::Flood),
                    ],
                );
                self.resources.dirty |= grbl_tool_change(ui, &mut p.grbl_tool_change);
            }
        }
        for error in crate::resources::profile_problems(&machine) {
            ui.colored_label(Color32::DARK_RED, error);
        }
        self.resources.machine = machine.id().to_owned();
        self.resources.draft.machines[index] = machine.clone();
    }
    /// The tool the selected operation's assignment currently addresses,
    /// resolved for display. `None` when there is no such assignment.
    pub(super) fn assigned_tool(&self, role: Role) -> Option<crate::resources::AssignedTool> {
        let document = self.document.as_ref()?;
        crate::resources::AssignedTool::of(&document.job, &document.raw.operation, role)
    }
}

impl App {
    pub(super) fn applied_machine_options(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        output: bool,
    ) {
        use cam_core::post::{Coolant, LengthCompensation, PathControl};
        let Some(mut machine) = self
            .document
            .as_ref()
            .and_then(|d| d.job.machine_configuration.clone())
        else {
            return;
        };
        let before = machine.clone();
        if !output && machine.controller == cam_core::post::machine::Controller::Grbl11 {
            select(
                ui,
                "Job work offset",
                &mut machine.work_offset,
                &["G54", "G55", "G56", "G57", "G58", "G59"].map(|s| (s, Some(s.to_owned()))),
            );
            select(
                ui,
                "Job coolant",
                &mut machine.coolant,
                &[("Off", Some(Coolant::Off)), ("Flood", Some(Coolant::Flood))],
            );
            grbl_tool_change(ui, &mut machine.grbl_tool_change);
        } else if !output {
            select(
                ui,
                "Job work offset",
                &mut machine.work_offset,
                &[
                    ("Unset", None),
                    ("G54", Some("G54".into())),
                    ("G55", Some("G55".into())),
                    ("G56", Some("G56".into())),
                    ("G57", Some("G57".into())),
                    ("G58", Some("G58".into())),
                    ("G59", Some("G59".into())),
                    ("G59.1", Some("G59.1".into())),
                    ("G59.2", Some("G59.2".into())),
                    ("G59.3", Some("G59.3".into())),
                ],
            );
            select(
                ui,
                "Job compensation",
                &mut machine.length_compensation,
                &[
                    ("Unset", None),
                    ("Macro managed", Some(LengthCompensation::MacroManaged)),
                    ("Tool table", Some(LengthCompensation::ToolTable)),
                ],
            );
        } else {
            select(
                ui,
                "Job coolant",
                &mut machine.coolant,
                &[
                    ("Unset", None),
                    ("Off", Some(Coolant::Off)),
                    ("Flood", Some(Coolant::Flood)),
                    ("Mist", Some(Coolant::Mist)),
                ],
            );
            let mut blend = machine
                .path_control
                .as_ref()
                .map(|mode| matches!(mode, PathControl::Blend { .. }));
            if select(
                ui,
                "Job path control",
                &mut blend,
                &[
                    ("Unset", None),
                    ("Exact path", Some(false)),
                    ("Blend", Some(true)),
                ],
            ) {
                machine.path_control = blend.map(|blend| {
                    if blend {
                        PathControl::Blend {
                            tolerance_mm: 0.,
                            naive_cam_tolerance_mm: None,
                        }
                    } else {
                        PathControl::ExactPath
                    }
                });
            }
        }
        if machine != before {
            let compensation_changed = machine.length_compensation != before.length_compensation;
            let mut clear = Vec::new();
            if machine.path_control != before.path_control {
                clear.push(36);
            }
            if compensation_changed
                && machine.length_compensation == Some(LengthCompensation::MacroManaged)
            {
                clear.extend([33, 39]);
                for row in &mut machine.tools {
                    row.length_offset_number = None;
                }
            }
            self.edit_job(ctx, &clear, |job| {
                job.machine_configuration = Some(machine);
                Ok(())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_failure_is_visible_in_the_library_and_preserves_its_buffer() {
        let ctx = egui::Context::default();
        let mut a = app();
        a.resources.draft = catalog();
        a.resources.dirty = true;
        let before = a.resource_stamp();
        a.io = Some((7, IoKind::LibraryImport));
        a.event(
            Event::Io {
                id: 7,
                result: Err("Cannot read library file".into()),
            },
            &ctx,
        );
        assert_eq!(
            a.resources.error.as_deref(),
            Some("Cannot read library file")
        );
        assert_eq!(a.resource_stamp(), before);
        assert!(a.resources.dirty);
    }
    #[test]
    fn combined_library_action_fills_blank_geometry_capabilities_direction_and_raw_fields_atomically()
     {
        let ctx = egui::Context::default();
        let mut a = app();
        let d = a.document.as_mut().unwrap();
        d.job.tools[0].geometry = None;
        d.job.tools[0].capabilities.plunge_capable = None;
        assert!(d.edit(12, String::new()).is_err());
        assert!(d.edit(13, String::new()).is_err());
        let before = d.job.clone();
        let mut library = catalog();
        library.library.tools[0].spindle_direction =
            Some(cam_core::project::SpindleDirection::Counterclockwise);
        let action = R::ApplyToolProfile {
            catalog: library,
            tool: "endmill".into(),
            preset: "rough".into(),
            operation: "carving".into(),
            role: Role::Endmill,
        };
        a.active = Some((1, a.revision));
        let result = engine::execute(
            &mut cam_service::retained::Retained::new(),
            Command::Resource {
                job: before.to_json().unwrap(),
                action: Box::new(action),
            },
        );
        a.accept(1, result, &ctx);
        let d = a.document.as_ref().unwrap();
        assert_eq!(d.text(12), "2.5");
        assert_eq!(d.text(13), "15");
        let t = crate::authoring::tool(&d.job, false).unwrap();
        assert_eq!(t.capabilities.plunge_capable, Some(true));
        assert_eq!(t.capabilities.ramp_capable, Some(true));
        assert_eq!(
            engine::settings(&d.job).endmill.spindle_direction,
            Some(cam_core::project::SpindleDirection::Counterclockwise)
        );
        assert_eq!(d.text(2), "1200");
        assert_eq!(
            engine::settings(&d.job).vbit,
            engine::settings(&before).vbit
        );
        assert_eq!(a.undo.len(), 1);
        a.undo(&ctx);
        assert_eq!(a.document.as_ref().unwrap().job, before);
        assert_eq!(a.document.as_ref().unwrap().text(12), "");
    }
    fn app() -> App {
        App {
            document: Some(Document::new(
                engine::open(include_str!("../../../fixtures/gui4/lettering.job.json")).unwrap(),
            )),
            ..Default::default()
        }
    }
    fn catalog() -> Catalog {
        Catalog::decode(include_str!("../../../fixtures/gui5/library.json")).unwrap()
    }
    #[test]
    fn committed_library_revision_survives_job_undo_and_conflict_keeps_partial_buffer() {
        let ctx = egui::Context::default();
        let mut a = app();
        a.resources.draft = catalog();
        a.resources.dirty = true;
        a.resources.busy = true;
        a.resource_request = Some((1, ResourceIntent::Save));
        let saved = StoredCatalog::next(None, catalog()).unwrap();
        a.accept_resources(1, Ok(Some(saved.clone())));
        assert_eq!(a.revision, 0);
        assert!(a.undo.is_empty());
        assert_eq!(a.resources.base.as_ref().unwrap().revision, 1);
        let command = R::Apply {
            operation: "carving".into(),
            role: Role::Endmill,
            catalog: catalog(),
            tool: "endmill".into(),
            preset: "rough".into(),
        };
        a.active = Some((2, a.revision));
        let result = engine::execute(
            &mut cam_service::retained::Retained::new(),
            Command::Resource {
                job: a.document.as_ref().unwrap().job.to_json().unwrap(),
                action: Box::new(command),
            },
        );
        a.accept(2, result, &ctx);
        assert_eq!(a.undo.len(), 1);
        assert_eq!(
            core::assignment_statuses(&a.document.as_ref().unwrap().job)[0].status,
            core::ProfileStatus::Applied
        );
        a.undo(&ctx);
        assert_eq!(a.resources.base.as_ref().unwrap().revision, 1);
        assert_eq!(
            core::assignment_statuses(&a.document.as_ref().unwrap().job)[0].status,
            core::ProfileStatus::Custom
        );
        a.resources.raw.insert("partial".into(), "-".into());
        a.resources.dirty = true;
        a.resources.busy = true;
        a.resource_request = Some((3, ResourceIntent::Save));
        a.accept_resources(3, Err("Revision conflict".into()));
        assert_eq!(a.resources.raw["partial"], "-");
        assert!(a.resources.dirty);
        assert!(!a.resources.busy);
        a.resource_request = Some((4, ResourceIntent::Compare));
        a.accept_resources(
            4,
            Ok(Some(StoredCatalog::next(Some(1), catalog()).unwrap())),
        );
        assert_eq!(a.resources.raw["partial"], "-");
        assert_eq!(a.resources.base.unwrap().revision, 1);
        assert_eq!(a.resources.conflict.unwrap().revision, 2);
    }
    #[test]
    fn stale_resource_job_completion_and_import_cannot_replace_new_edits() {
        let ctx = egui::Context::default();
        let mut a = app();
        a.active = Some((1, a.revision));
        let result = engine::execute(
            &mut cam_service::retained::Retained::new(),
            Command::Resource {
                job: a.document.as_ref().unwrap().job.to_json().unwrap(),
                action: Box::new(R::Apply {
                    operation: "carving".into(),
                    role: Role::Endmill,
                    catalog: catalog(),
                    tool: "endmill".into(),
                    preset: "rough".into(),
                }),
            },
        );
        a.document.as_mut().unwrap().edit(2, "777".into()).unwrap();
        a.changed(&ctx);
        a.accept(1, result, &ctx);
        assert_eq!(a.document.as_ref().unwrap().text(2), "777");
        assert_eq!(
            core::assignment_statuses(&a.document.as_ref().unwrap().job)[0].status,
            core::ProfileStatus::Custom
        );
        a.io = Some((2, IoKind::LibraryImport));
        a.resource_import_stamp = Some(a.resource_stamp());
        a.resources.draft.id = "newer-edits".into();
        a.event(
            Event::Io {
                id: 2,
                result: Ok(IoValue::Job(serde_json::to_string(&catalog()).unwrap())),
            },
            &ctx,
        );
        assert_eq!(a.resources.draft.id, "newer-edits");
        assert!(a.resources.status.contains("changed while choosing"));
    }
}
