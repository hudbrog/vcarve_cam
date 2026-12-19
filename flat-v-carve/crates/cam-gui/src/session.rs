//! GUI2's bounded adapter over the released ui-9 service. Lives only in the
//! persistent compute process/Worker; neither a serialized plan nor a client
//! receipt can enter the retained service.
use crate::compute::{Package, SceneMeta, package};
use crate::sim::Motion;
use cam_core::project::v5::{self, CamJobV5, OperationSettingsV5};
use cam_service::collection::{CollectionCommand as C, CollectionScope};
use cam_service::retained::Retained;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;

pub const PROTOCOL: &str = "gui2-retained-5";
pub const FLOWER: &str = include_str!("../../../fixtures/gui2/flower.job.json");
pub const PROFILE: &str = include_str!("../../../fixtures/gui2/machine.json");
/// Motion bound for uncompressed interactive previews. Native passive plots
/// also use a bounded, losslessly compressed scene.
///
/// The whole execution travels to the display process as one payload: the
/// motion section (two 28-byte vertices per motion) plus the replayable motion
/// stream (88 bytes per motion, including arc data) is 144 bytes per motion, and the bounded stock
/// display grids transport at most 64 MiB of stock for physical presets
/// (their checkpoint ladder stays in the worker). The native worker refuses a
/// response above 128 MB. The 250,000-motion display bound leaves room for
/// stock and metadata within that transfer limit (the M workload plus
/// headroom). Above it the job is refused by name instead of
/// being truncated.
pub const MOTION_LIMIT: usize = 250_000;
/// Bound on the timeline's visible path groups (one per executed stage).
pub const MAX_DISPLAY_GROUPS: usize = 32;

/// Display admission for a generated execution. The comparison is the
/// transport/display bound only; it never weakens a machining limit.
pub fn admit_motions(motions: usize) -> Result<(), String> {
    if motions > MOTION_LIMIT {
        return Err(format!(
            "This plan has {motions} motions; the display admits at most {MOTION_LIMIT} \
             without truncation. Split the job into smaller operations before simulating."
        ));
    }
    Ok(())
}
thread_local! { static SERVICE: RefCell<Retained> = RefCell::new(Retained::new()); }
thread_local! { static DISPLAY: RefCell<Option<Display>> = const { RefCell::new(None) }; }
struct Display {
    fingerprint: String,
    playback: crate::sim::Playback,
    motions: Vec<Motion>,
    meta: crate::stock_preview::PreviewMeta,
    /// What a display-preset change needs to re-derive the raster from the same
    /// retained execution: the stock, the tools, the plan's requested
    /// resolution and the stage boundaries the timeline seeks to.
    stock: crate::sim::Stock,
    tools: Vec<crate::sim::ToolSpec>,
    resolution: crate::sim::Resolution,
    marks: Vec<usize>,
    preset: crate::stock_preview::DisplayPreset,
    /// The trimmed scene this execution last answered a generation with, so a
    /// matching revalidation can return it instead of rebuilding one.
    scene: Option<RetainedScene>,
}

/// The scene one generation produced, with the job readings it was built
/// from: while they stand, a revalidation of the same execution answers with
/// this scene — patched to carry the current document — instead of
/// rebuilding the projections, the motion vertices, the machine checks and
/// the stock rasters for an execution that did not change.
struct RetainedScene {
    /// The artwork state the scene projected.
    artwork_key: String,
    /// The tool list including assemblies, the machine configuration and the
    /// operation list as serialized JSON: the display-facing readings the
    /// machining identity does not cover.
    tools: String,
    machine: String,
    operations: String,
    scope: GenerateScope,
    preset: crate::stock_preview::DisplayPreset,
    meta: SceneMeta,
    payload: std::sync::Arc<Vec<u8>>,
}

impl RetainedScene {
    /// The scene answers for this job when the artwork state, the tool list,
    /// the machine configuration, the operation list, the display preset and
    /// the scope are the ones it was generated from; the machining identity
    /// match already covered everything else the scene reads.
    fn answers(
        &self,
        artwork_key: &str,
        job: &CamJobV5,
        scope: &GenerateScope,
        preset: crate::stock_preview::DisplayPreset,
    ) -> bool {
        self.artwork_key == artwork_key
            && self.scope == *scope
            && self.preset == preset
            && Some(&self.tools) == serde_json::to_string(&job.tools).ok().as_ref()
            && Some(&self.machine)
                == serde_json::to_string(&job.machine_configuration)
                    .ok()
                    .as_ref()
            && Some(&self.operations) == serde_json::to_string(&job.operations).ok().as_ref()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    Operation {
        job: String,
        action: crate::operation_authoring::Action,
    },
    ImportSvg {
        filename: String,
        svg: String,
    },
    Artwork {
        job: String,
        /// The operation whose selection this command edits. Geometry belongs
        /// to one operation, so the command never guesses from document order.
        operation_id: String,
        action: ArtworkCommand,
    },
    Resource {
        job: String,
        action: Box<crate::resources::ResourceCommand>,
    },
    Preview {
        job: String,
        /// The artwork key the display already holds. When it still matches
        /// the job's artwork state the reply omits the artwork report fields
        /// instead of re-transporting geometry the display adopted already.
        #[serde(default)]
        have_artwork: Option<String>,
    },
    ValidatePlan {
        job: String,
        handle: String,
        scope: GenerateScope,
        #[serde(default)]
        preset: crate::stock_preview::DisplayPreset,
        #[serde(default)]
        have_artwork: Option<String>,
    },
    Seek {
        handle: String,
        prefix: usize,
    },
    /// Re-derive the display raster from the retained execution at another
    /// resolution. Nothing is replanned and no machining value changes.
    DisplayPreset {
        handle: String,
        preset: crate::stock_preview::DisplayPreset,
    },
    Open {
        json: String,
    },
    ApplyProfile {
        job: String,
        json: String,
    },
    Generate {
        job: String,
        scope: GenerateScope,
        #[serde(default)]
        preset: crate::stock_preview::DisplayPreset,
        #[serde(default)]
        have_artwork: Option<String>,
    },
    Prepare {
        job: String,
        handle: String,
    },
}

/// The executed prefix a generation request covers. `ThroughOperation` is the
/// plan scope GUI7 exports from: the retained plan binds it, so preparation can
/// never widen it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum GenerateScope {
    AllEnabled,
    ThroughOperation { operation_id: String },
}

impl GenerateScope {
    pub fn wire(&self) -> CollectionScope {
        match self {
            Self::AllEnabled => CollectionScope::AllEnabled,
            Self::ThroughOperation { operation_id } => CollectionScope::ThroughOperation {
                operation_id: operation_id.clone(),
            },
        }
    }
    pub fn readiness(&self) -> v5::ReadinessScope {
        match self {
            Self::AllEnabled => v5::ReadinessScope::AllEnabled,
            Self::ThroughOperation { operation_id } => v5::ReadinessScope::ThroughOperation {
                operation_id: operation_id.clone(),
            },
        }
    }
}

impl Command {
    /// Generate every enabled operation. Scoped generation is an explicit
    /// [`GenerateScope`] so a prefix is never inferred from document order.
    pub fn generate(job: impl Into<String>) -> Self {
        Command::Generate {
            job: job.into(),
            scope: GenerateScope::AllEnabled,
            preset: crate::stock_preview::DisplayPreset::Standard,
            have_artwork: None,
        }
    }
    /// Generate at the display resolution the session asked for.
    pub fn generate_at(
        job: impl Into<String>,
        preset: crate::stock_preview::DisplayPreset,
    ) -> Self {
        Command::Generate {
            job: job.into(),
            scope: GenerateScope::AllEnabled,
            preset,
            have_artwork: None,
        }
    }
    /// An artwork command for the whole job (the operation-scoped selection
    /// commands name their target operation explicitly).
    pub fn artwork(job: impl Into<String>, action: ArtworkCommand) -> Self {
        Command::Artwork {
            job: job.into(),
            operation_id: String::new(),
            action,
        }
    }
    /// Revalidation a display without adopted artwork asked for.
    pub fn validate_plan(job: impl Into<String>, handle: impl Into<String>) -> Self {
        Command::ValidatePlan {
            job: job.into(),
            handle: handle.into(),
            scope: GenerateScope::AllEnabled,
            preset: crate::stock_preview::DisplayPreset::Standard,
            have_artwork: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ArtworkCommand {
    /// Replace the Flat V-carve operation's own filled-component selection.
    CarveSelection {
        references: Vec<v5::GeometryRef>,
    },
    /// Replace the drill operation's own marker-point selection.
    DrillSelection {
        references: Vec<v5::GeometryRef>,
    },
    KnifeOutlines {
        item: v5::ArtworkItemId,
    },
    KnifeStart {
        reference: Option<v5::GeometryRef>,
        fraction: f64,
    },
    PlotSelection {
        references: Vec<v5::GeometryRef>,
    },
    RemoveUndrawablePlotPaths,
    KnifeSelection {
        references: Vec<v5::GeometryRef>,
    },
    /// Replace a Profile operation's closed-contour selection with explicit
    /// per-row sides.
    ProfileSelection {
        rows: Vec<crate::profile::SelectionRow>,
    },
    /// Author one manual tab anchor against the current catalogue.
    ProfileTabAnchor {
        action: crate::profile::TabAnchorAction,
    },
    /// Choose the profile's cut start (`None` = automatic source seam).
    ProfileStart {
        wire_id: Option<String>,
        fraction: f64,
    },
    /// Reattach an unresolved profile start or manual tab anchor.
    ProfileAnchorReattach {
        start: bool,
        index: usize,
        wire_id: String,
        fraction: Option<f64>,
    },
    AddMany {
        files: Vec<crate::platform::SvgFile>,
    },
    Duplicate {
        item: v5::ArtworkItemId,
    },
    Reorder {
        items: Vec<v5::ArtworkItemId>,
    },
    Add {
        filename: String,
        svg: String,
    },
    Replace {
        item: v5::ArtworkItemId,
        filename: String,
        svg: String,
    },
    Delete {
        item: v5::ArtworkItemId,
    },
    Repair {
        expected: v5::GeometryRef,
        replacement: v5::GeometryRef,
    },
}

fn artwork_command(
    job: &CamJobV5,
    operation_id: &str,
    action: ArtworkCommand,
) -> Result<(CamJobV5, Value), String> {
    use v5::commands;
    // Artwork has one reading now: every element publishes its subpaths as
    // centrelines and its filled subpaths as regions, so adding artwork does
    // not depend on which operation happens to be selected.
    let interpretation = v5::SvgInterpretation::default();
    let target = if operation_id.is_empty() {
        job.operations
            .first()
            .map(|operation| operation.id.clone())
            .unwrap_or_default()
    } else {
        operation_id.to_owned()
    };
    let mut rejected = Vec::new();
    let (outcome, selected) = match action {
        ArtworkCommand::CarveSelection { references } => {
            if !matches!(
                crate::session::kind(job, &target),
                Some(OperationKind::FlatVcarve | OperationKind::Pocket)
            ) {
                return Err(
                    "Select a Flat V-carve or Pocket operation before selecting its geometry"
                        .into(),
                );
            }
            // Only the displayed catalogue's exact references are accepted:
            // a reference from a replaced source is reattached deliberately,
            // never rebound by re-sending it.
            let available = &crate::artwork_cache::projections(job)?.components;
            if references
                .iter()
                .any(|reference| !available.iter().any(|c| &c.reference == reference))
            {
                return Err("Selected geometry changed; select the filled components again".into());
            }
            let outcome = commands::set_component_selection(
                job,
                &target,
                &crate::authoring::picks(&references),
            )
            .map_err(|e| e.to_string())?;
            return Ok((
                open(&outcome.job.to_json().map_err(|e| e.to_string())?)?,
                json!({"kind":"carve_selection","issues":outcome.issues}),
            ));
        }
        ArtworkCommand::DrillSelection { references } => {
            if crate::session::drill(job, &target).is_none() {
                return Err("Select a drill operation before selecting its holes".into());
            }
            // Only the displayed catalogue's exact point references are
            // accepted, exactly as the component selection insists.
            let available: Vec<_> = crate::artwork_cache::projections(job)?
                .points
                .iter()
                .map(|point| point.reference.clone())
                .collect();
            if references
                .iter()
                .any(|reference| !available.contains(reference))
            {
                return Err("Selected markers changed; select the drill points again".into());
            }
            let outcome =
                commands::set_point_selection(job, &target, &crate::authoring::picks(&references))
                    .map_err(|e| e.to_string())?;
            return Ok((
                open(&outcome.job.to_json().map_err(|e| e.to_string())?)?,
                json!({"kind":"drill_selection","issues":outcome.issues}),
            ));
        }
        ArtworkCommand::KnifeOutlines { item } => {
            let result = crate::knife_outlines::create(job, &item)?;
            let active = result.artwork.last().map(|i| i.id.clone());
            return Ok((
                result,
                json!({"kind":"knife_outlines","activeArtwork":active}),
            ));
        }
        ArtworkCommand::KnifeStart {
            reference,
            fraction,
        } => {
            return Ok((
                crate::knife::set_start_in(job, &target, reference.as_ref(), fraction)?,
                json!({"kind":"knife_start"}),
            ));
        }
        ArtworkCommand::RemoveUndrawablePlotPaths => {
            let outcome =
                commands::remove_undrawable_plot_paths(job, &target).map_err(|e| e.to_string())?;
            return Ok((
                outcome.job,
                json!({"kind":"plot_selection","issues":outcome.issues}),
            ));
        }
        ArtworkCommand::PlotSelection { references } => {
            crate::plot::settings(job, &target)
                .ok_or("Select a plot operation before selecting paths")?;
            return Ok((
                crate::knife::select_chains_in(job, &target, &references)?,
                json!({"kind":"plot_selection"}),
            ));
        }
        ArtworkCommand::KnifeSelection { references } => {
            return Ok((
                crate::knife::select_in(job, &target, &references)?,
                json!({"kind":"knife_selection"}),
            ));
        }
        ArtworkCommand::ProfileSelection { rows } => {
            return Ok((
                crate::profile::select_in(job, &target, &rows)?,
                json!({"kind":"profile_selection"}),
            ));
        }
        ArtworkCommand::ProfileTabAnchor { action } => {
            let candidate = crate::profile::tab_anchor(job, &target, &action)?;
            return Ok((
                open(&candidate.to_json().map_err(|e| e.to_string())?)?,
                json!({"kind":"profile_tab_anchor"}),
            ));
        }
        ArtworkCommand::ProfileStart { wire_id, fraction } => {
            let candidate =
                crate::profile::start_anchor(job, &target, wire_id.as_deref(), fraction)?;
            return Ok((
                open(&candidate.to_json().map_err(|e| e.to_string())?)?,
                json!({"kind":"profile_start"}),
            ));
        }
        ArtworkCommand::ProfileAnchorReattach {
            start,
            index,
            wire_id,
            fraction,
        } => {
            let anchor = if start {
                v5::commands::AnchorTarget::Start
            } else {
                v5::commands::AnchorTarget::Tab(index)
            };
            let candidate = crate::profile::reattach(job, &target, anchor, &wire_id, fraction)?;
            return Ok((
                open(&candidate.to_json().map_err(|e| e.to_string())?)?,
                json!({"kind":"profile_anchor_reattach"}),
            ));
        }
        ArtworkCommand::AddMany { files } => {
            let inputs = files
                .into_iter()
                .filter_map(|file| match file.content {
                    Ok(svg) => Some(commands::ArtworkInput {
                        filename: file.filename,
                        svg,
                        interpretation: interpretation.clone(),
                        placement: Default::default(),
                        name: None,
                    }),
                    Err(error) => {
                        rejected.push(format!("{}: {}", file.filename, error));
                        None
                    }
                })
                .collect();
            let result = commands::add_artwork(job, inputs).map_err(|e| e.to_string())?;
            rejected.extend(
                result
                    .rejected
                    .iter()
                    .map(|r| format!("{}: {}", r.filename, r.error)),
            );
            if result.outcome.affected.is_empty() {
                return Err(rejected.join("\n"));
            }
            let selected = result.outcome.job.artwork.last().map(|i| i.id.clone());
            (result.outcome, selected)
        }
        ArtworkCommand::Duplicate { item } => {
            let result =
                commands::duplicate_artwork(job, &item, None).map_err(|e| e.to_string())?;
            let selected = result
                .job
                .artwork
                .iter()
                .find(|i| !job.artwork.iter().any(|old| old.id == i.id))
                .map(|i| i.id.clone());
            (result, selected)
        }
        ArtworkCommand::Reorder { items } => (
            commands::reorder_artwork(job, &items).map_err(|e| e.to_string())?,
            None,
        ),
        ArtworkCommand::Add { filename, svg } => {
            let result = commands::add_artwork(
                job,
                vec![commands::ArtworkInput {
                    filename,
                    svg,
                    interpretation,
                    placement: Default::default(),
                    name: None,
                }],
            )
            .map_err(|e| e.to_string())?;
            if let Some(rejection) = result.rejected.first() {
                return Err(rejection.error.to_string());
            }
            let selected = result.outcome.job.artwork.last().map(|i| i.id.clone());
            (result.outcome, selected)
        }
        ArtworkCommand::Replace {
            item,
            filename,
            svg,
        } => (
            commands::replace_artwork(
                job,
                &item,
                cam_core::job::SourceSnapshot { filename, svg },
                None,
            )
            .map_err(|e| e.to_string())?,
            Some(item),
        ),
        ArtworkCommand::Delete { item } => (
            commands::remove_artwork(job, &item).map_err(|e| e.to_string())?,
            None,
        ),
        ArtworkCommand::Repair {
            expected,
            replacement,
        } => {
            if crate::session::operation(job, &target).is_none() {
                return Err("Select an operation before repairing its selection".into());
            }
            // Reject a target picked from an obsolete displayed catalogue.
            if !crate::artwork_cache::projections(job)?
                .components
                .iter()
                .any(|c| c.reference == replacement)
            {
                return Err("Replacement source changed; pick the component again".into());
            }
            (
                commands::replace_component_reference(
                    job,
                    &target,
                    &expected,
                    &v5::artwork::GeometryPick {
                        artwork_item_id: replacement.artwork_item_id.clone(),
                        kind: replacement.kind,
                        local_geometry_id: replacement.local_geometry_id,
                    },
                )
                .map_err(|e| e.to_string())?,
                None,
            )
        }
    };
    let mut outcome = outcome;
    // The first artwork added to a job that has no stock yet also brings
    // that page's stock — the same defaults a fresh SVG import starts with.
    // A job that began as "New job" otherwise keeps an unset stock, and the
    // stock never renders until every value is typed in by hand.
    let first_page_stock = (job.artwork.is_empty()
        && outcome.job.artwork.len() > job.artwork.len()
        && outcome.job.setup.stock.xy.is_none())
    .then(|| outcome.job.artwork.last())
    .flatten()
    .and_then(|item| crate::authoring::svg_page_stock(item).ok());
    if let Some(page) = first_page_stock {
        outcome.job.setup.stock.xy = Some(page);
        if outcome.job.setup.stock.thickness_mm.is_none() {
            outcome.job.setup.stock.thickness_mm = Some(18.);
        }
    }
    let report = json!({"kind":"artwork", "activeArtwork":selected, "issues":outcome.issues,"rejectedFiles":rejected});
    let job = open(&outcome.job.to_json().map_err(|e| e.to_string())?)?;
    Ok((job, report))
}

pub fn open(text: &str) -> Result<CamJobV5, String> {
    if text.len() > 8_000_000 {
        return Err("GUI2 supports jobs up to 8 MB".into());
    }
    let job = CamJobV5::from_json(text).map_err(|e| e.to_string())?;
    if job.operations.len() > crate::operation_authoring::MAX_OPERATIONS
        || job.operations.iter().any(|op| {
            !matches!(
                op.settings,
                OperationSettingsV5::FlatVcarve(_)
                    | OperationSettingsV5::Pocket(_)
                    | OperationSettingsV5::Face(_)
                    | OperationSettingsV5::Profile(_)
                    | OperationSettingsV5::DragKnife(_)
                    | OperationSettingsV5::CenterlinePlot(_)
                    | OperationSettingsV5::Drill(_)
            )
        })
    {
        return Err(format!(
            "This workspace supports SVG and sketch artwork and up to {} ordered Flat V-carve, Pocket, Face, Profile, Drag knife, Centerline Plot or Drill operations; the current document was retained",
            crate::operation_authoring::MAX_OPERATIONS
        ));
    }
    Ok(job)
}

/// The operation with this stable ID, if the document still carries it.
pub fn operation<'a>(job: &'a CamJobV5, id: &str) -> Option<&'a v5::OperationV5> {
    job.operations.iter().find(|op| op.id == id)
}

pub fn operation_mut<'a>(job: &'a mut CamJobV5, id: &str) -> Option<&'a mut v5::OperationV5> {
    job.operations.iter_mut().find(|op| op.id == id)
}

/// The selected operation's kind, or None when the job has no operations.
pub fn kind(job: &CamJobV5, id: &str) -> Option<OperationKind> {
    Some(match &operation(job, id)?.settings {
        OperationSettingsV5::Pocket(_) => OperationKind::Pocket,
        OperationSettingsV5::FlatVcarve(_) => OperationKind::FlatVcarve,
        OperationSettingsV5::Face(_) => OperationKind::Face,
        OperationSettingsV5::Profile(_) => OperationKind::Profile,
        OperationSettingsV5::DragKnife(_) => OperationKind::DragKnife,
        OperationSettingsV5::CenterlinePlot(_) => OperationKind::CenterlinePlot,
        OperationSettingsV5::Drill(_) => OperationKind::Drill,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    CenterlinePlot,
    Pocket,
    FlatVcarve,
    Face,
    Profile,
    DragKnife,
    Drill,
}

/// Display name of one operation's kind.
pub fn kind_label(job: &CamJobV5, id: &str) -> &'static str {
    match kind(job, id) {
        Some(OperationKind::Pocket) => "Pocket",
        Some(OperationKind::Face) => "Face",
        Some(OperationKind::FlatVcarve) => "Flat V-carve",
        Some(OperationKind::DragKnife) => "Drag knife",
        Some(OperationKind::Profile) => "Profile",
        Some(OperationKind::CenterlinePlot) => "Centerline Plot",
        Some(OperationKind::Drill) => "Drill",
        None => "Operation",
    }
}

pub fn face<'a>(job: &'a CamJobV5, id: &str) -> Option<&'a v5::FaceSettingsV5> {
    match &operation(job, id)?.settings {
        OperationSettingsV5::Face(settings) => Some(settings),
        _ => None,
    }
}

pub fn face_mut<'a>(job: &'a mut CamJobV5, id: &str) -> Option<&'a mut v5::FaceSettingsV5> {
    match &mut operation_mut(job, id)?.settings {
        OperationSettingsV5::Face(settings) => Some(settings),
        _ => None,
    }
}

pub fn drill<'a>(job: &'a CamJobV5, id: &str) -> Option<&'a v5::DrillSettingsV5> {
    match &operation(job, id)?.settings {
        OperationSettingsV5::Drill(settings) => Some(settings),
        _ => None,
    }
}

/// The Flat V-carve settings of the first Flat V-carve operation. Kept for the
/// GUI2–GUI6 call sites that still address the established carving workflow;
/// new code addresses an explicit operation ID.
pub fn settings(job: &CamJobV5) -> &v5::FlatVcarveSettingsV5 {
    carving(job).expect("operation is a Flat V-carve")
}

pub fn settings_in<'a>(job: &'a CamJobV5, id: &str) -> Option<&'a v5::FlatVcarveSettingsV5> {
    match &operation(job, id)?.settings {
        OperationSettingsV5::FlatVcarve(settings) => Some(settings),
        _ => None,
    }
}

pub fn carving(job: &CamJobV5) -> Option<&v5::FlatVcarveSettingsV5> {
    job.operations.iter().find_map(|op| match &op.settings {
        OperationSettingsV5::FlatVcarve(s) => Some(s),
        _ => None,
    })
}

pub fn run(command: Command) -> Result<(SceneMeta, Vec<u8>), String> {
    SERVICE.with(|service| execute(&mut service.borrow_mut(), command))
}

fn terminal(reply: &Value) -> Result<(), String> {
    if reply["task"]["state"] == "succeeded" {
        return Ok(());
    }
    // A failed task carries the engine's structured diagnostic; present its
    // code and message rather than a raw JSON object.
    let diagnostic = &reply["task"]["diagnostic"];
    match diagnostic["message"].as_str() {
        Some(message) => Err(match diagnostic["code"].as_str() {
            Some(code) => format!("{code}: {message}"),
            None => message.into(),
        }),
        None => Err(format!("{diagnostic}")),
    }
}

/// Enabled operations inside a scope, in document order. A prefix scope that
/// names an unknown operation is an error, never a silent whole-job plan.
fn scoped_operations<'a>(
    job: &'a CamJobV5,
    scope: &v5::ReadinessScope,
) -> Result<Vec<&'a v5::OperationV5>, String> {
    match scope {
        v5::ReadinessScope::AllEnabled => {
            Ok(job.operations.iter().filter(|op| op.enabled).collect())
        }
        v5::ReadinessScope::ThroughOperation { operation_id } => {
            let Some(end) = job.operations.iter().position(|op| op.id == *operation_id) else {
                return Err(format!(
                    "The selected operation '{operation_id}' is no longer in this job"
                ));
            };
            Ok(job.operations[..=end]
                .iter()
                .filter(|op| op.enabled)
                .collect())
        }
    }
}

pub fn execute(service: &mut Retained, command: Command) -> Result<(SceneMeta, Vec<u8>), String> {
    // The fall-through arms end in one outline; each says whether its reply
    // carries the artwork report fields. An arm whose reply the display
    // adopts artwork from says yes; an arm the display only reads job values
    // from says no; the display-driven arms (Preview, ValidatePlan) ask the
    // artwork cache what the display already holds.
    let (job, report, artwork) = match command {
        Command::Seek { handle, prefix } => {
            let plan = service.generated_plan(&handle).map_err(|e| e.to_string())?;
            return DISPLAY.with(|display| {
                let mut display = display.borrow_mut();
                let display = display.as_mut().filter(|d| d.fingerprint == plan.trusted.plan().execution_fingerprint).ok_or("Display execution expired; generate again")?;
                if prefix > display.motions.len() { return Err("Stock motion outside retained execution".into()); }
                let seek = display.playback.seek(&display.motions, prefix)?;
                let field = &display.playback.field;
                let cells = field.packed_tile_bytes();
                let mut meta = display.meta.clone();
                meta.frames = vec![crate::stock_preview::FrameMeta { prefix, stats:field.stats.clone(),checksum:field.checksum(),versions:field.versions.clone(),allocated:field.versions.iter().enumerate().filter(|(i,_)|field.tile_allocated(*i)).map(|(i,_)|i as u32).collect() }];
                let display_memory = json!({
                    "fieldBytes": display.playback.field.allocated_bytes(),
                    "checkpointBytes": display.playback.checkpoint_bytes(),
                    "motionBytes": display.motions.len() * std::mem::size_of::<Motion>(),
                });
                package(Package {name:String::new(),job:String::new(),report:json!({"protocol":PROTOCOL,"gui2":{"kind":"seek","prefix":prefix,"handle":handle,"replayed":seek.replayed,"replayedFrom":seek.from,"preset":meta.preset.wire(),"key":meta.key,"cellMm":meta.cell_mm,"displayMemory":display_memory}}),programs:vec![],bounds:[0.,0.,1.,1.],contour_vertices:0,rough_vertices:0,vertices:vec![],preview:Some(crate::stock_preview::Preview {meta,cells:vec![cells]}),sim:None})
            });
        }
        // Another display resolution for the same retained execution. The plan,
        // its motions and every machining value are untouched; only the raster,
        // its checkpoints and the simulation key change.
        Command::DisplayPreset { handle, preset } => {
            let plan = service.generated_plan(&handle).map_err(|e| e.to_string())?;
            let fingerprint = plan.trusted.plan().execution_fingerprint.clone();
            return DISPLAY.with(|display| {
                let mut display = display.borrow_mut();
                let display = display
                    .as_mut()
                    .filter(|d| d.fingerprint == fingerprint)
                    .ok_or("Display execution expired; generate again")?;
                let position = display.playback.position;
                if display.preset == preset {
                    let field = &display.playback.field;
                    let cells = field.packed_tile_bytes();
                    let mut meta = display.meta.clone();
                    meta.frames = vec![crate::stock_preview::FrameMeta { prefix: position, stats: field.stats.clone(), checksum: field.checksum(), versions: field.versions.clone(), allocated: field.versions.iter().enumerate().filter(|(i, _)| field.tile_allocated(*i)).map(|(i, _)| i as u32).collect() }];
                    let display_memory = json!({
                        "fieldBytes": display.playback.field.allocated_bytes(),
                        "checkpointBytes": display.playback.checkpoint_bytes(),
                        "motionBytes": display.motions.len() * std::mem::size_of::<Motion>(),
                    });
                    return package(Package {name:String::new(),job:String::new(),report:json!({"protocol":PROTOCOL,"gui2":{"kind":"preset","handle":handle,"preset":preset.wire(),"key":meta.key,"cellMm":meta.cell_mm,"prefix":position,"retainedBytes":meta.retained_bytes,"checkpoints":1,"changed":false,"displayMemory":display_memory}}),programs:vec![],bounds:[0.,0.,1.,1.],contour_vertices:0,rough_vertices:0,vertices:vec![],preview:Some(crate::stock_preview::Preview {meta,cells:vec![cells]}),sim:None});
                }
                let input = crate::sim::Input {
                    stock: display.stock,
                    tools: display.tools.clone(),
                    resolution: display.resolution,
                    motions: display.motions.clone(),
                    prefixes: vec![],
                };
                let preview = crate::stock_preview::build_with_marks(
                    &input,
                    &display.marks,
                    preset,
                    &display.fingerprint,
                )?;
                let mut seed = Vec::with_capacity(preview.meta.frames.len());
                for (index, frame) in preview.meta.frames.iter().enumerate() {
                    let field = crate::sim::Field::from_packed(
                        preview.meta.stock,
                        &input.tools,
                        preview.meta.cell_mm,
                        preview.cells.get(index).ok_or("Missing rebuilt checkpoint")?,
                        &frame.versions,
                        &frame.allocated,
                        frame.stats.clone(),
                    )?;
                    seed.push((frame.prefix, field));
                }
                let mut playback = crate::sim::Playback::seed(
                    seed.last().ok_or("No rebuilt checkpoints")?.1.clone(),
                    seed[0].1.clone(),
                    seed,
                    preset.budget(),
                );
                // The comparison the review asks for keeps the same playhead.
                playback.seek(&display.motions, position)?;
                let checkpoints = preview.meta.frames.len();
                let cells = playback.field.packed_tile_bytes();
                let frame = crate::stock_preview::FrameMeta {
                    prefix: position,
                    stats: playback.field.stats.clone(),
                    checksum: playback.field.checksum(),
                    versions: playback.field.versions.clone(),
                    allocated: playback
                        .field
                        .versions
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| playback.field.tile_allocated(*i))
                        .map(|(i, _)| i as u32)
                        .collect(),
                };
                display.playback = playback;
                display.preset = preset;
                let mut meta = preview.meta;
                meta.frames = vec![frame];
                display.meta = meta.clone();
                let display_memory = json!({
                    "fieldBytes": display.playback.field.allocated_bytes(),
                    "checkpointBytes": display.playback.checkpoint_bytes(),
                    "motionBytes": display.motions.len() * std::mem::size_of::<Motion>(),
                });
                package(Package {name:String::new(),job:String::new(),report:json!({"protocol":PROTOCOL,"gui2":{"kind":"preset","handle":handle,"preset":preset.wire(),"key":meta.key,"cellMm":meta.cell_mm,"prefix":position,"retainedBytes":meta.retained_bytes,"checkpoints":checkpoints,"changed":true,"displayMemory":display_memory}}),programs:vec![],bounds:[0.,0.,1.,1.],contour_vertices:0,rough_vertices:0,vertices:vec![],preview:Some(crate::stock_preview::Preview {meta,cells:vec![cells]}),sim:None})
            });
        }
        Command::Operation { job, action } => {
            // Adding an operation selects it so its unset inputs are what the
            // editor addresses next; every other edit keeps the current
            // selection unless it no longer exists.
            let active = match &action {
                crate::operation_authoring::Action::Add { operation_id, .. } => {
                    Some(operation_id.clone())
                }
                _ => None,
            };
            (
                crate::operation_authoring::apply(&open(&job)?, action)?,
                json!({"kind":"operation","activeOperation":active}),
                // The display keeps its adopted artwork; an operation edit
                // cannot change it.
                false,
            )
        }
        Command::ImportSvg { filename, svg } => (
            crate::authoring::import_svg(filename, svg)?,
            json!({"kind":"imported"}),
            true,
        ),
        Command::Artwork {
            job,
            operation_id,
            action,
        } => {
            let (job, report) = artwork_command(&open(&job)?, &operation_id, action)?;
            (job, report, true)
        }
        Command::Resource { job, action } => {
            let job = open(&job)?;
            let clear = action.clear_fields(&job);
            let clear_mappings = matches!(
                action.as_ref(),
                crate::resources::ResourceCommand::Machine { .. }
            );
            (
                (*action).execute(&job)?,
                json!({"kind":"resource","clearFields":clear,"clearMappings":clear_mappings}),
                // The display reads copied values only; its artwork stands.
                false,
            )
        }
        Command::Preview { job, have_artwork } => {
            let job = open(&job)?;
            let artwork =
                crate::artwork_cache::reply_includes_artwork(&job, have_artwork.as_deref());
            (job, json!({"kind":"preview"}), artwork)
        }
        Command::ValidatePlan {
            job,
            handle,
            scope,
            preset,
            have_artwork,
        } => {
            let job = open(&job)?;
            let artwork =
                crate::artwork_cache::reply_includes_artwork(&job, have_artwork.as_deref());
            let retained = service.generated_plan(&handle).ok();
            let identity =
                cam_core::sequence::OperationPlanV5::machining_identity(&job, &scope.readiness())
                    .ok();
            if let Some(retained) =
                retained.filter(|p| Some(&p.machining_identity) == identity.as_ref())
            {
                let plan = retained.trusted.plan();
                // The retained execution already answered with a scene built
                // from these same readings: return it, patched to carry the
                // current document, instead of rebuilding one for an
                // execution that did not change.
                if let Some(reused) =
                    reuse_generated_scene(&job, plan, &handle, &scope, preset, artwork)
                {
                    return Ok(reused);
                }
                let mut result = scene(
                    &job,
                    plan,
                    json!({"kind":"revalidated","handle":handle,"scope":scope,"executionFingerprint":plan.execution_fingerprint,"checks":retained.checks,"generationIssues":plan.generation_diagnostics}),
                    preset,
                    artwork,
                )?;
                // Transport parity with generation: the checkpoint ladder stays
                // worker-side and the reply carries the final frame.
                let transported = crate::compute::Scene {
                    meta: result.0.clone(),
                    payload: std::sync::Arc::new(std::mem::take(&mut result.1)),
                };
                result.1 = if result.0.stock.is_some() {
                    crate::compute::final_stock_frame(&mut result.0, &transported.payload)?
                } else {
                    std::sync::Arc::try_unwrap(transported.payload).unwrap_or_else(|p| (*p).clone())
                };
                return Ok(result);
            }
            return outline(&job, json!({"kind":"stale"}), artwork);
        }
        Command::Open { json } => (open(&json)?, json!({"kind":"opened"}), true),
        Command::ApplyProfile { job, json } => {
            let mut job = open(&job)?;
            let machine = cam_core::post::machine::MachineProfile::from_json(&json)
                .map_err(|e| e.to_string())?;
            let profile = v5::machine::apply_profile(&job, &machine, machine.id())
                .map_err(|e| e.to_string())?;
            job = profile.job;
            job.setup.clearance_above_stock_mm = Some(machine.clearance());
            (job, json!({"kind":"profile"}), true)
        }
        Command::Generate {
            job,
            scope,
            preset,
            have_artwork,
        } => {
            let job = open(&job)?;
            if job.operations.is_empty() {
                return Err("Add an operation before generating".into());
            }
            let readiness = scope.readiness();
            let mut issues = Vec::new();
            for operation in scoped_operations(&job, &readiness)? {
                issues.extend(
                    v5::inspection::inspect_operation_fields(&job, &operation.id)
                        .map_err(|e| e.to_string())?,
                );
            }
            issues.extend(
                v5::references::planning_readiness(&job, &readiness)
                    .map_err(|e| e.to_string())?
                    .blockers(),
            );
            if !issues.is_empty() {
                return outline(&job, json!({"kind":"issues", "issues":issues}), false);
            }
            let reply = service
                .execute_driven(C::Generate {
                    job: json!(job),
                    scope: scope.wire(),
                })
                .map_err(|e| e.to_string())?;
            terminal(&reply)?;
            let handle = reply["task"]["planHandle"]
                .as_str()
                .ok_or("Missing retained plan handle")?;
            let retained = service.generated_plan(handle).map_err(|e| e.to_string())?;
            let plan = retained.trusted.plan();
            // Native plot scenes can use the bounded compressed mailbox.
            if cfg!(target_arch = "wasm32")
                || !plan
                    .stages
                    .iter()
                    .all(|s| s.role == cam_core::sequence::StageRole::Plot)
            {
                admit_motions(plan.motions.len())?;
            }
            let artwork =
                crate::artwork_cache::reply_includes_artwork(&job, have_artwork.as_deref());
            let mut result = scene(
                &job,
                plan,
                json!({"kind":"generated", "handle":handle, "scope":scope,
                "checks":retained.checks, "generationIssues":plan.generation_diagnostics, "executionFingerprint":plan.execution_fingerprint, "retained":reply["retained"]}),
                preset,
                artwork,
            )?;
            let scene = crate::compute::Scene {
                meta: result.0.clone(),
                payload: std::sync::Arc::new(std::mem::take(&mut result.1)),
            };
            // An incomplete plan has no executed stage: the scene carries the
            // inspection and reasons, and there is nothing to seed playback
            // with. Everything else keeps its stock preview.
            let (Some(input), Some(meta)) = (scene.sim_input()?, scene.meta.stock.as_ref()) else {
                result.1 =
                    std::sync::Arc::try_unwrap(scene.payload).unwrap_or_else(|p| (*p).clone());
                return Ok(result);
            };
            let mut seed = Vec::new();
            for (index, frame) in meta.frames.iter().enumerate() {
                let field = crate::sim::Field::from_packed(
                    meta.stock,
                    &input.tools,
                    meta.cell_mm,
                    scene.stock_cells(index).ok_or("Missing checkpoint")?,
                    &frame.versions,
                    &frame.allocated,
                    frame.stats.clone(),
                )?;
                seed.push((frame.prefix, field));
            }
            let playback = crate::sim::Playback::seed(
                seed.last().ok_or("No checkpoints")?.1.clone(),
                seed[0].1.clone(),
                seed,
                preset.budget(),
            );
            // CPU-side display memory the worker holds for this execution: the
            // live field plus the seeded checkpoint copies. The packed frames in
            // the payload are counted separately by the display.
            let display_memory = json!({
                "fieldBytes": playback.field.allocated_bytes(),
                "checkpointBytes": playback.checkpoint_bytes(),
                "motionBytes": input.motions.len() * std::mem::size_of::<Motion>(),
            });
            result.0.report["gui2"]["displayMemory"] = display_memory;
            // The stage boundaries the timeline seeks to. Kept in the worker so
            // a display-preset change can re-derive the raster without
            // replanning: the same execution, at another resolution.
            let marks: Vec<usize> = plan
                .stages
                .iter()
                .map(|stage| stage.motion_range.1)
                .chain(std::iter::once(0))
                .collect();
            DISPLAY.with(|d| {
                *d.borrow_mut() = Some(Display {
                    fingerprint: plan.execution_fingerprint.clone(),
                    playback,
                    motions: input.motions,
                    meta: meta.clone(),
                    stock: meta.stock,
                    tools: input.tools,
                    resolution: input.resolution,
                    marks,
                    preset,
                    scene: None,
                })
            });
            result.1 = if preset.cell_mm().is_some() {
                crate::compute::final_stock_frame(&mut result.0, &scene.payload)?
            } else {
                std::sync::Arc::try_unwrap(scene.payload).unwrap_or_else(|p| (*p).clone())
            };
            // Keep the scene this execution answered with, against the job
            // readings it was built from, for a matching revalidation. The
            // kept scene transports the final stock frame whatever the reply
            // carried: a revalidation reply always does.
            let retained_scene = crate::artwork_cache::projections(&job)
                .ok()
                .and_then(|artwork| {
                    let mut meta = result.0.clone();
                    let payload = if meta.stock.is_some() {
                        crate::compute::final_stock_frame(&mut meta, &result.1).ok()?
                    } else {
                        result.1.clone()
                    };
                    Some(RetainedScene {
                        artwork_key: artwork.key.clone(),
                        tools: serde_json::to_string(&job.tools).ok()?,
                        machine: serde_json::to_string(&job.machine_configuration).ok()?,
                        operations: serde_json::to_string(&job.operations).ok()?,
                        scope: scope.clone(),
                        preset,
                        meta,
                        payload: std::sync::Arc::new(payload),
                    })
                });
            DISPLAY.with(|d| {
                if let Some(display) = d.borrow_mut().as_mut() {
                    display.scene = retained_scene;
                }
            });
            return Ok(result);
        }
        Command::Prepare { job, handle } => {
            let job = open(&job)?;
            use cam_core::post::{machine::Controller, sequence::OutputLayout};
            let layout = if job.machine_configuration.as_ref().is_some_and(|m| {
                m.controller == Controller::Grbl11 && m.grbl_tool_change.separate_files()
            }) {
                OutputLayout::SequentialFiles
            } else {
                OutputLayout::OneProgram
            };
            let reply = service
                .execute_driven(C::PrepareOutput {
                    job: json!(job),
                    plan_handle: handle,
                    layout,
                })
                .map_err(|e| e.to_string())?;
            terminal(&reply)?;
            let task = reply["task"]["taskId"]
                .as_str()
                .ok_or("Missing preparation task")?;
            let bundle = service
                .execute(C::PreparedOutput {
                    task_id: task.into(),
                })
                .map_err(|e| e.to_string())?;
            let handle = bundle["bundle"]["bundleHandle"]
                .as_str()
                .ok_or("Missing bundle")?;
            let mut prepared =
                json!({"kind":"prepared","bundle":bundle["bundle"],"retained":bundle["retained"]});
            let mut files = Vec::new();
            for entry in bundle["bundle"]["files"]
                .as_array()
                .ok_or("Missing checked files")?
            {
                let filename = entry["filename"].as_str().ok_or("Missing filename")?;
                let mut bytes = service
                    .execute(C::ReadPreparedBytes {
                        bundle_handle: handle.into(),
                        filename: filename.into(),
                    })
                    .map_err(|e| e.to_string())?;
                files.push(bytes["file"].take());
            }
            if layout == OutputLayout::SequentialFiles {
                prepared["files"] = Value::Array(files);
            } else {
                prepared["file"] = files.pop().ok_or("Missing checked file")?;
            }
            (
                job, prepared,
                // The display reads the checked bundle; its artwork stands.
                false,
            )
        }
    };
    outline(&job, report, artwork)
}

/// The retained scene a matching revalidation can answer with: the scene
/// this execution's generation answered with, when every display-facing
/// reading it was built from still describes the job — the artwork state,
/// the tool list, the machine configuration, the operation list, the preset
/// and the scope (the identity match covered the machining inputs). The
/// patched metadata carries the current document and name; the payload is
/// byte-identical, so the display's resident pages stay valid.
fn reuse_generated_scene(
    job: &CamJobV5,
    plan: &cam_core::sequence::OperationPlanV5,
    handle: &str,
    scope: &GenerateScope,
    preset: crate::stock_preview::DisplayPreset,
    artwork_fields: bool,
) -> Option<(SceneMeta, Vec<u8>)> {
    let artwork_key = crate::artwork_cache::projections(job).ok()?.key.clone();
    DISPLAY.with(|d| {
        let display = d.borrow();
        let display = display.as_ref().filter(|display| {
            display.fingerprint == plan.execution_fingerprint
                && display
                    .scene
                    .as_ref()
                    .is_some_and(|scene| scene.answers(&artwork_key, job, scope, preset))
        })?;
        let scene = display.scene.as_ref()?;
        if artwork_fields && scene.meta.report["gui2"]["chains"].is_null() {
            return None;
        }
        let mut meta = scene.meta.clone();
        let gui2 = &mut meta.report["gui2"];
        gui2["kind"] = json!("revalidated");
        gui2["handle"] = json!(handle);
        gui2["scope"] = json!(scope);
        gui2["executionFingerprint"] = json!(plan.execution_fingerprint);
        if !artwork_fields && let Some(fields) = gui2.as_object_mut() {
            for field in ["components", "chains", "profileContours", "drillPoints"] {
                fields.remove(field);
            }
        }
        meta.job = job.to_json().ok()?;
        meta.name = job.name.clone();
        // The metadata size follows the patched document, the same two-pass
        // accounting the scene package performs.
        meta.report["transport"] = serde_json::to_value(&meta.transport).ok()?;
        for _ in 0..2 {
            meta.transport.metadata_bytes = serde_json::to_vec(&meta).ok()?.len();
        }
        Some((meta, (*scene.payload).clone()))
    })
}

fn outline(job: &CamJobV5, report: Value, artwork: bool) -> Result<(SceneMeta, Vec<u8>), String> {
    crate::scene::build_reply(
        job,
        None,
        report,
        crate::stock_preview::DisplayPreset::Standard,
        artwork,
    )
}

pub fn scene(
    job: &CamJobV5,
    plan: &cam_core::sequence::OperationPlanV5,
    report: Value,
    preset: crate::stock_preview::DisplayPreset,
    artwork: bool,
) -> Result<(SceneMeta, Vec<u8>), String> {
    crate::scene::build_reply(job, Some(plan), report, preset, artwork)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='40mm' height='20mm' viewBox='0 0 40 20'><path id='shape' fill-rule='evenodd' d='M0 0H20V20H0Z'/></svg>";

    /// A first artwork added to a job that has no stock yet brings the page
    /// stock, the same defaults a fresh SVG import starts with — a job that
    /// began as "New job" otherwise never shows stock until it is typed in.
    #[test]
    fn first_artwork_into_an_empty_job_brings_the_page_stock() {
        let job = crate::operation_authoring::empty_job();
        let (imported, _) = artwork_command(
            &job,
            "",
            ArtworkCommand::Add {
                filename: "page.svg".into(),
                svg: PAGE_SVG.into(),
            },
        )
        .unwrap();
        let stock = imported.setup.stock;
        let page = stock.xy.expect("page stock populated");
        assert!((page.min_x_mm - 0.).abs() < 1e-6);
        assert!((page.min_y_mm - 0.).abs() < 1e-6);
        assert!((page.width_mm - 40.).abs() < 1e-6);
        assert!((page.length_mm - 20.).abs() < 1e-6);
        assert_eq!(stock.thickness_mm, Some(18.));
    }

    /// A job that already carries artwork keeps its stock when more artwork
    /// arrives: the page stock is a first-import default, not an update.
    #[test]
    fn later_artwork_keeps_the_existing_stock() {
        let job = crate::authoring::import_svg("first.svg".into(), PAGE_SVG.into()).unwrap();
        let before = job.setup.stock.clone();
        let (imported, _) = artwork_command(
            &job,
            "",
            ArtworkCommand::Add {
                filename: "second.svg".into(),
                svg: PAGE_SVG.into(),
            },
        )
        .unwrap();
        assert_eq!(imported.setup.stock.xy, before.xy);
        assert_eq!(imported.setup.stock.thickness_mm, before.thickness_mm);
    }

    /// The display sends the artwork key it already holds with its preview
    /// and revalidation commands. While that key names the job's artwork
    /// state the reply omits the artwork report fields — the display keeps
    /// the ones it adopted — and names the state either way; a stale key, an
    /// artwork edit, or an unadvertised display ships the fields again. The
    /// per-item spans always travel: the viewport filters hidden artwork
    /// from them per frame.
    #[test]
    fn preview_and_revalidation_omit_artwork_the_display_holds() {
        let job = CamJobV5::from_json(include_str!(
            "../../../fixtures/pocket/two-pockets.job.json"
        ))
        .unwrap();
        let text = job.to_json().unwrap();
        let mut service = Retained::new();

        let (full, _) = execute(
            &mut service,
            Command::Preview {
                job: text.clone(),
                have_artwork: None,
            },
        )
        .unwrap();
        let reply = &full.report["gui2"];
        for field in ["components", "chains", "profileContours", "drillPoints"] {
            assert!(reply[field].is_array(), "{field} travels to a bare display");
        }
        let key = reply["artworkKey"].as_str().unwrap().to_owned();

        let (omitted, _) = execute(
            &mut service,
            Command::Preview {
                job: text.clone(),
                have_artwork: Some(key.clone()),
            },
        )
        .unwrap();
        let reply = &omitted.report["gui2"];
        for field in ["components", "chains", "profileContours", "drillPoints"] {
            assert!(reply[field].is_null(), "{field} stays with the display");
        }
        assert!(reply["artworkSpans"].is_array(), "spans always travel");
        assert_eq!(reply["artworkKey"].as_str(), Some(key.as_str()));

        let (stale, _) = execute(
            &mut service,
            Command::Preview {
                job: text.clone(),
                have_artwork: Some("an artwork state the display cannot hold".into()),
            },
        )
        .unwrap();
        assert!(stale.report["gui2"]["components"].is_array());

        let mut renamed = job.clone();
        renamed.artwork[0].name = "renamed source".into();
        let (rekeyed, _) = execute(
            &mut service,
            Command::Preview {
                job: renamed.to_json().unwrap(),
                have_artwork: Some(key.clone()),
            },
        )
        .unwrap();
        assert!(
            rekeyed.report["gui2"]["components"].is_array(),
            "an artwork edit rekeys, so the fields travel again"
        );

        // Revalidation follows the same rule on both outcomes.
        let (generated, _) = execute(&mut service, Command::generate(text.clone())).unwrap();
        let handle = generated.report["gui2"]["handle"]
            .as_str()
            .unwrap()
            .to_owned();
        let (revalidated, _) = execute(
            &mut service,
            Command::ValidatePlan {
                job: text.clone(),
                handle: handle.clone(),
                scope: GenerateScope::AllEnabled,
                preset: Default::default(),
                have_artwork: Some(key),
            },
        )
        .unwrap();
        assert_eq!(revalidated.report["gui2"]["kind"], "revalidated");
        assert!(revalidated.report["gui2"]["components"].is_null());

        let mut unmachined = job;
        unmachined.operations[0].enabled = false;
        let (stale_plan, _) = execute(
            &mut service,
            Command::ValidatePlan {
                job: unmachined.to_json().unwrap(),
                handle,
                scope: GenerateScope::AllEnabled,
                preset: Default::default(),
                have_artwork: None,
            },
        )
        .unwrap();
        assert_eq!(stale_plan.report["gui2"]["kind"], "stale");
        assert!(stale_plan.report["gui2"]["components"].is_array());
    }

    /// A revalidation whose job still reads exactly as the generated one
    /// answers with the retained scene — one final stock frame, metadata
    /// patched to carry the current document. A display-facing change that
    /// the machining identity does not cover (a document rename) still
    /// reuses; changes that do (another display preset, new unselected
    /// artwork) rebuild. Every revalidation reply transports the final frame
    /// while the generation's checkpoint ladder stays worker-side.
    #[test]
    fn a_matching_revalidation_reuses_the_generated_scene() {
        let job = CamJobV5::from_json(include_str!(
            "../../../fixtures/pocket/two-pockets.job.json"
        ))
        .unwrap();
        let text = job.to_json().unwrap();
        let mut service = Retained::new();
        let (generated, generated_payload) =
            execute(&mut service, Command::generate(text.clone())).unwrap();
        assert!(
            generated.report["transport"]["stockCheckpoints"]
                .as_u64()
                .unwrap()
                > 1,
            "a standard generation still publishes its checkpoint ladder"
        );
        let handle = generated.report["gui2"]["handle"]
            .as_str()
            .unwrap()
            .to_owned();

        let validate = |service: &mut Retained, job: String, handle: &str, preset| {
            execute(
                service,
                Command::ValidatePlan {
                    job,
                    handle: handle.into(),
                    scope: GenerateScope::AllEnabled,
                    preset,
                    have_artwork: None,
                },
            )
            .unwrap()
        };

        // The same document: the retained scene answers, carrying it — as
        // one final stock frame, not the ladder the generation published.
        let (meta, payload) = validate(&mut service, text.clone(), &handle, Default::default());
        assert_eq!(meta.report["gui2"]["kind"], "revalidated");
        assert_ne!(
            payload, generated_payload,
            "a revalidation transports the final frame, not the ladder"
        );
        assert!(payload.len() < generated_payload.len());
        assert_eq!(meta.report["transport"]["stockCheckpoints"], 1);
        assert!(meta.report["gui2"]["components"].is_array());
        assert_eq!(
            meta.job, text,
            "the patched metadata carries the current document"
        );

        // A rename touches neither machining nor the artwork state: the same
        // retained scene answers, named for the renamed document.
        let mut renamed = job.clone();
        renamed.name = "renamed job".into();
        let renamed_text = renamed.to_json().unwrap();
        let (meta, renamed_payload) =
            validate(&mut service, renamed_text, &handle, Default::default());
        assert_eq!(meta.report["gui2"]["kind"], "revalidated");
        assert_eq!(payload, renamed_payload);
        assert_eq!(meta.name, "renamed job");

        // Another display preset re-derives the raster: same execution,
        // different transported bytes, still one final frame.
        let (meta, coarse) = validate(
            &mut service,
            text.clone(),
            &handle,
            crate::stock_preview::DisplayPreset::Coarse,
        );
        assert_eq!(meta.report["gui2"]["kind"], "revalidated");
        assert_ne!(coarse, payload);
        assert_eq!(meta.report["transport"]["stockCheckpoints"], 1);

        // New unselected artwork widens the artwork state the scene projected
        // while the machining identity stands: the scene is rebuilt for it.
        let added = v5::commands::add_artwork(
            &job,
            vec![v5::commands::ArtworkInput {
                filename: "wider.svg".into(),
                svg: PAGE_SVG.into(),
                interpretation: v5::SvgInterpretation::default(),
                placement: Default::default(),
                name: None,
            }],
        )
        .unwrap();
        let widened = added.outcome.job;
        let (meta, widened_payload) = validate(
            &mut service,
            widened.to_json().unwrap(),
            &handle,
            Default::default(),
        );
        assert_eq!(meta.report["gui2"]["kind"], "revalidated");
        assert_ne!(widened_payload, payload);
        assert!(meta.report["gui2"]["components"].is_array());
        assert_eq!(meta.report["transport"]["stockCheckpoints"], 1);
    }
}
