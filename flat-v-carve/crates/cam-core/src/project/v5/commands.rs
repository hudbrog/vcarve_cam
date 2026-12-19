//! Typed schema-5 document commands for the artwork collection, geometry
//! assignment and fit stock (plan sections 22.3, 22.4, 22.5 and the H2 slice
//! of 22.11).
//!
//! Every command is a pure function over the current document: it either
//! returns an updated document plus its post-command reference issues and
//! the stable affected identities, or fails without touching anything — a
//! failed command can never partially rewrite other artwork, selections or
//! settings. Selection inputs are [`artwork::GeometryPick`]s naming the
//! owner, kind and local ID: the command itself binds the item's *current*
//! source revision and contour fingerprint, so assignments cannot carry
//! stale revisions, and it validates every pick against the shared
//! [`super::artwork`] resolver.
//!
//! Fit stock follows the proposal/commit split: [`propose_fit_stock`]
//! computes placed bounds plus margins without mutating the document;
//! [`apply_stock_rectangle`] changes physical stock only when its result is
//! explicitly applied.
use super::{
    ArtworkContent, ArtworkItemId, CamJobV5, ContourAnchorV5, GeometryRef, GeometryRefKind,
    OperationSettingsV5, ProfileContourV5, ProfileSettingsV5, SetupBounds, StartSelectionV5,
    SvgInterpretation, TabPlacementV5, artwork,
};
use crate::{
    geometry::{Diagnostic, Result},
    job::SourceSnapshot,
    operations::LocatedDiagnostic,
    project::{ContourSide, RectXY, TraversalDirection},
    svg::{MAX_SVG_BYTES, Placement},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A stable entity a command affected, for undo grouping and UI refresh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AffectedEntity {
    ArtworkItem(ArtworkItemId),
    Operation(String),
    Setup,
    /// A job tool snapshot was created or replaced (H4 resource commands).
    JobTool(String),
    /// The applied machine configuration changed.
    MachineConfiguration,
}

/// The uniform result of a document command: the updated document, the
/// located issues of the new state (the same list `inspect_references`
/// produces, so callers never re-derive it), and the stable affected IDs.
#[derive(Clone, Debug)]
pub struct CommandOutcome {
    pub job: CamJobV5,
    pub issues: Vec<LocatedDiagnostic>,
    pub affected: Vec<AffectedEntity>,
}

impl CommandOutcome {
    /// Validate the candidate structurally, enforce the aggregate serialized
    /// budget, then inspect references. Failing any step preserves the prior
    /// document because commands never mutate their input.
    pub(crate) fn commit(mut job: CamJobV5, mut affected: Vec<AffectedEntity>) -> Result<Self> {
        job.to_json()?;
        affected.extend(
            super::resources::prune_unused_placeholders(&mut job)
                .into_iter()
                .map(AffectedEntity::JobTool),
        );
        let issues = super::references::inspect_references(&job)?.issues;
        Ok(Self {
            job,
            issues,
            affected,
        })
    }
}

fn command_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("ARTWORK_COMMAND", message).at_stage("project")
}

fn kind_name(kind: GeometryRefKind) -> &'static str {
    match kind {
        GeometryRefKind::FilledComponent => "filled component",
        GeometryRefKind::ClosedContour => "closed contour",
        GeometryRefKind::Centerline => "centerline chain",
        GeometryRefKind::Point => "marker point",
    }
}

/// One file offered to [`add_artwork`].
#[derive(Clone, Debug)]
pub struct ArtworkInput {
    pub filename: String,
    pub svg: String,
    pub interpretation: SvgInterpretation,
    pub placement: Placement,
    /// Display name; defaults to the filename.
    pub name: Option<String>,
}

/// One file rejected by [`add_artwork`], with its own error.
#[derive(Clone, Debug)]
pub struct FileRejection {
    pub filename: String,
    pub error: Diagnostic,
}

#[derive(Clone, Debug)]
pub struct AddArtworkOutcome {
    pub outcome: CommandOutcome,
    pub rejected: Vec<FileRejection>,
}

/// Normalize a filename into the document identifier alphabet: identifiers,
/// not raw filenames, are the owner key of qualified geometry, so no
/// unescaped path or name ever enters an identity.
fn id_base_from_filename(filename: &str) -> String {
    let stem = match filename.rsplit_once('.') {
        Some((stem, _)) => stem,
        None => filename,
    };
    let mut normalized = String::new();
    let mut dash = false;
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            normalized.push(c);
            dash = false;
        } else if !dash {
            normalized.push('-');
            dash = true;
        }
    }
    let trimmed = normalized.trim_matches('-');
    let base = if trimmed.is_empty() {
        "artwork".to_string()
    } else {
        trimmed.to_string()
    };
    // Leave room for the uniqueness suffix inside the 100-byte ID limit.
    base.chars().take(90).collect()
}

fn fresh_id(used: &BTreeSet<String>, base: &str) -> ArtworkItemId {
    let base = if crate::preview::valid_id(base) {
        base.to_string()
    } else {
        "artwork".to_string()
    };
    let mut candidate = base.clone();
    let mut suffix = 2;
    while used.contains(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    ArtworkItemId(candidate)
}

fn used_item_ids(job: &CamJobV5) -> BTreeSet<String> {
    job.artwork.iter().map(|item| item.id.0.clone()).collect()
}

// Deleted owners remain reserved while referenced. Otherwise importing an
// identical same-named file could silently repair a dangling assignment.
fn reserved_item_ids(job: &CamJobV5) -> BTreeSet<String> {
    let mut used = used_item_ids(job);
    let mut reserve = |r: &GeometryRef| {
        used.insert(r.artwork_item_id.0.clone());
    };
    for operation in &job.operations {
        match &operation.settings {
            OperationSettingsV5::Pocket(s) => {
                for r in &s.components {
                    reserve(r);
                }
            }
            OperationSettingsV5::FlatVcarve(s) => {
                for r in &s.components {
                    reserve(r);
                }
            }
            OperationSettingsV5::Profile(s) => {
                for c in &s.contours {
                    reserve(&c.geometry);
                }
                if let StartSelectionV5::Anchor(a) = &s.start {
                    reserve(&a.geometry);
                }
                if let Some(tabs) = &s.tabs
                    && let TabPlacementV5::Manual { anchors } = &tabs.placement
                {
                    for a in anchors {
                        reserve(&a.geometry);
                    }
                }
            }
            OperationSettingsV5::DragKnife(s) => {
                for r in &s.chains {
                    reserve(r);
                }
                if let StartSelectionV5::Anchor(a) = &s.start {
                    reserve(&a.geometry);
                }
            }
            OperationSettingsV5::CenterlinePlot(s) => {
                for r in &s.chains {
                    reserve(r);
                }
            }
            OperationSettingsV5::Drill(s) => {
                for r in &s.points {
                    reserve(r);
                }
            }
            OperationSettingsV5::Face(_) => {}
        }
    }
    used
}

fn item_index(job: &CamJobV5, id: &ArtworkItemId) -> Result<usize> {
    job.artwork
        .iter()
        .position(|item| item.id == *id)
        .ok_or_else(|| command_error(format!("unknown artwork item '{}'", id.0)))
}

/// Batch-import artwork: per-file rejections (oversized or unimportable
/// content) are reported individually, the accepted additions commit
/// together, and the aggregate document budget rejects the whole command
/// with the prior document preserved. Existing selections never expand onto
/// the new items (plan section 22.3).
pub fn add_artwork(job: &CamJobV5, inputs: Vec<ArtworkInput>) -> Result<AddArtworkOutcome> {
    let mut rejected = vec![];
    let mut candidate = job.clone();
    let mut used = reserved_item_ids(job);
    let mut affected = vec![];
    for input in inputs {
        if input.svg.len() > MAX_SVG_BYTES {
            rejected.push(FileRejection {
                filename: input.filename.clone(),
                error: Diagnostic::new(
                    "PROJECT_RESOURCE_LIMIT",
                    format!(
                        "file '{}' exceeds the {} byte per-item source limit",
                        input.filename, MAX_SVG_BYTES
                    ),
                )
                .at_stage("project"),
            });
            continue;
        }
        let item = super::ArtworkItem {
            id: fresh_id(&used, &id_base_from_filename(&input.filename)),
            name: input.name.clone().unwrap_or_else(|| input.filename.clone()),
            content: ArtworkContent::Svg(SourceSnapshot {
                filename: input.filename.clone(),
                svg: input.svg.clone(),
            }),
            import_settings: input.interpretation.clone(),
            placement: input.placement.clone(),
        };
        if let Err(error) = artwork::item_catalogue(&item) {
            rejected.push(FileRejection {
                filename: input.filename.clone(),
                error,
            });
            continue;
        }
        used.insert(item.id.0.clone());
        affected.push(AffectedEntity::ArtworkItem(item.id.clone()));
        candidate.artwork.push(item);
    }
    let outcome = CommandOutcome::commit(candidate, affected)?;
    Ok(AddArtworkOutcome { outcome, rejected })
}

/// Rename one item. Display names never participate in the source revision,
/// so references stay valid.
pub fn rename_artwork(job: &CamJobV5, id: &ArtworkItemId, name: &str) -> Result<CommandOutcome> {
    let index = item_index(job, id)?;
    let mut candidate = job.clone();
    candidate.artwork[index].name = name.to_string();
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(id.clone())])
}

/// Duplicate one item: a new item ID and qualified geometry identities, with
/// operation assignments left unchanged — nothing selects the duplicate yet.
pub fn duplicate_artwork(
    job: &CamJobV5,
    id: &ArtworkItemId,
    new_name: Option<&str>,
) -> Result<CommandOutcome> {
    let index = item_index(job, id)?;
    let source = job.artwork[index].clone();
    let mut used = reserved_item_ids(job);
    let base = format!("{}-copy", source.id.0);
    let new_id = fresh_id(&used, &base);
    used.insert(new_id.0.clone());
    let duplicate = super::ArtworkItem {
        id: new_id.clone(),
        name: new_name
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} (copy)", source.name)),
        ..source
    };
    let mut candidate = job.clone();
    // Insert directly after the source: display convenience only.
    candidate.artwork.insert(index + 1, duplicate);
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(new_id)])
}

/// Reorder the artwork collection. Row order is display organization only:
/// it never defines machining order (the operations vector alone does) and
/// references resolve the same way afterwards.
pub fn reorder_artwork(job: &CamJobV5, ordered: &[ArtworkItemId]) -> Result<CommandOutcome> {
    let mut remaining: BTreeSet<String> = used_item_ids(job);
    let mut requested = BTreeSet::new();
    for id in ordered {
        if !remaining.remove(&id.0) || !requested.insert(id.0.clone()) {
            return Err(command_error(format!(
                "artwork reorder must list every existing item exactly once; '{}' is unknown or repeated",
                id.0
            )));
        }
    }
    if !remaining.is_empty() {
        return Err(command_error(format!(
            "artwork reorder is missing item(s) [{}]",
            remaining.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    let mut candidate = job.clone();
    candidate.artwork = ordered
        .iter()
        .map(|id| {
            job.artwork
                .iter()
                .find(|item| item.id == *id)
                .cloned()
                .expect("validated above")
        })
        .collect();
    CommandOutcome::commit(
        candidate,
        ordered
            .iter()
            .map(|id| AffectedEntity::ArtworkItem(id.clone()))
            .collect(),
    )
}

/// Replace one item's content (and optionally its interpretation), keeping
/// the item ID. Unimportable content is rejected with the old source
/// unchanged; valid changed content commits a new source revision and the
/// resulting unresolved references are reported as issues rather than
/// repaired. Identical bytes and interpretation retain every reference.
pub fn replace_artwork(
    job: &CamJobV5,
    id: &ArtworkItemId,
    snapshot: SourceSnapshot,
    interpretation: Option<SvgInterpretation>,
) -> Result<CommandOutcome> {
    let index = item_index(job, id)?;
    if snapshot.svg.len() > MAX_SVG_BYTES {
        return Err(command_error(format!(
            "replacement content exceeds the {} byte per-item source limit",
            MAX_SVG_BYTES
        )));
    }
    let replaced = super::ArtworkItem {
        id: id.clone(),
        name: job.artwork[index].name.clone(),
        content: ArtworkContent::Svg(snapshot),
        import_settings: interpretation
            .unwrap_or_else(|| job.artwork[index].import_settings.clone()),
        placement: job.artwork[index].placement.clone(),
    };
    if let Err(error) = artwork::item_catalogue(&replaced) {
        return Err(command_error(format!(
            "artwork item '{}' could not be replaced: {}",
            id.0, error.message
        )));
    }
    let mut candidate = job.clone();
    candidate.artwork[index] = replaced;
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(id.clone())])
}

/// Add a headless sketch, including an empty or unsatisfied draft. Structural
/// errors reject the transaction; machining readiness is reported in `issues`.
pub fn add_sketch(
    job: &CamJobV5,
    name: String,
    sketch: crate::sketch::SketchDocument,
    interpretation: SvgInterpretation,
    placement: Placement,
) -> Result<CommandOutcome> {
    let id = fresh_id(&reserved_item_ids(job), &id_base_from_filename(&name));
    let mut candidate = job.clone();
    candidate.artwork.push(super::ArtworkItem {
        id: id.clone(),
        name,
        content: ArtworkContent::Sketch(sketch),
        import_settings: interpretation,
        placement,
    });
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(id)])
}

/// Atomically apply authored coordinates/constraints. Only currently bound
/// selections with equal explicit provenance advance to the new revision.
/// Anchors advance only when their complete source boundary is unchanged;
/// changed boundaries require an explicit anchor reassignment.
pub fn apply_sketch(
    job: &CamJobV5,
    id: &ArtworkItemId,
    sketch: crate::sketch::SketchDocument,
) -> Result<CommandOutcome> {
    Ok(apply_sketch_with_report(job, id, sketch)?.outcome)
}

mod sketch_lifecycle;
pub use sketch_lifecycle::{
    BindingChange, BindingImpact, OutputChange, OutputImpact, SketchApplyOutcome,
    SketchApplyReport, apply_sketch_with_report,
};

/// Remove one item. Its references stay in the document as typed dangling
/// references with their owner IDs; inspection reports them until they are
/// reassigned or reattached.
pub fn remove_artwork(job: &CamJobV5, id: &ArtworkItemId) -> Result<CommandOutcome> {
    let index = item_index(job, id)?;
    let mut candidate = job.clone();
    candidate.artwork.remove(index);
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(id.clone())])
}

/// Move (or scale/rotate) one item. Placement edits preserve every
/// reference and anchor fraction; anchors re-resolve through the new
/// placement into their new setup positions, and no other item moves.
pub fn place_artwork(
    job: &CamJobV5,
    id: &ArtworkItemId,
    placement: Placement,
) -> Result<CommandOutcome> {
    let index = item_index(job, id)?;
    let mut candidate = job.clone();
    candidate.artwork[index].placement = placement;
    CommandOutcome::commit(candidate, vec![AffectedEntity::ArtworkItem(id.clone())])
}

/// Resolve one pick against the combined catalogue and bind the item's
/// current revision. The entry also supplies its fingerprint for anchor construction.
fn bind_pick<'a>(
    catalogue: &'a artwork::CombinedCatalogue,
    pick: &artwork::GeometryPick,
    context: &str,
) -> Result<&'a artwork::CatalogueEntry> {
    let item = catalogue.item(&pick.artwork_item_id).ok_or_else(|| {
        command_error(format!(
            "{context} addresses unknown artwork item '{}'",
            pick.artwork_item_id.0
        ))
    })?;
    if let Some(detail) = &item.import_error {
        return Err(command_error(format!(
            "{context} addresses artwork item '{}' whose content failed to import: {detail}",
            pick.artwork_item_id.0
        )));
    }
    item.entries
        .iter()
        .find(|entry| {
            entry.kind == pick.kind && entry.reference.local_geometry_id == pick.local_geometry_id
        })
        .ok_or_else(|| {
            command_error(format!(
                "{context} addresses unknown {} '{}' in artwork item '{}'",
                kind_name(pick.kind),
                pick.local_geometry_id,
                pick.artwork_item_id.0
            ))
        })
}

fn operation_index(job: &CamJobV5, operation_id: &str) -> Result<usize> {
    job.operations
        .iter()
        .position(|op| op.id == operation_id)
        .ok_or_else(|| command_error(format!("unknown operation '{operation_id}'")))
}

/// Replace a Flat V-carve operation's filled-component selection. An empty
/// list clears the selection (an incomplete operation); every pick must be
/// a filled component that exists in its item's current catalogue.
pub fn set_component_selection(
    job: &CamJobV5,
    operation_id: &str,
    components: &[artwork::GeometryPick],
) -> Result<CommandOutcome> {
    let catalogue = artwork::inspect_artwork(job)?;
    let mut bound = Vec::with_capacity(components.len());
    for (index, pick) in components.iter().enumerate() {
        if pick.kind != GeometryRefKind::FilledComponent {
            return Err(command_error(format!(
                "operation '{operation_id}' selects filled components; '{}' in item '{}' is a {}",
                pick.local_geometry_id,
                pick.artwork_item_id.0,
                kind_name(pick.kind)
            )));
        }
        bound.push(
            bind_pick(
                &catalogue,
                pick,
                &format!("operation '{operation_id}' components[{index}]"),
            )?
            .reference
            .clone(),
        );
    }
    let index = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    match &mut candidate.operations[index].settings {
        OperationSettingsV5::FlatVcarve(settings) => settings.components = bound,
        OperationSettingsV5::Pocket(settings) => settings.components = bound,
        _ => {
            return Err(command_error(format!(
                "operation '{operation_id}' does not select filled components"
            )));
        }
    }
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// Replace one exact Flat V-carve reference with an explicitly chosen current
/// component. Other unresolved references remain untouched for separate repair.
pub fn replace_component_reference(
    job: &CamJobV5,
    operation_id: &str,
    expected: &GeometryRef,
    replacement: &artwork::GeometryPick,
) -> Result<CommandOutcome> {
    if replacement.kind != GeometryRefKind::FilledComponent {
        return Err(command_error("Replacement must be a filled component"));
    }
    let catalogue = artwork::inspect_artwork(job)?;
    let bound = bind_pick(&catalogue, replacement, "replacement")?
        .reference
        .clone();
    let index = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    let components = match &mut candidate.operations[index].settings {
        OperationSettingsV5::FlatVcarve(settings) => &mut settings.components,
        OperationSettingsV5::Pocket(settings) => &mut settings.components,
        _ => {
            return Err(command_error(
                "Expected an operation selecting filled components",
            ));
        }
    };
    if !components.contains(expected) {
        return Err(command_error(
            "Reference changed before repair; select it again",
        ));
    }
    for reference in components.iter_mut() {
        if reference == expected {
            *reference = bound.clone();
        }
    }
    let mut unique = Vec::new();
    components.retain(|r| {
        if unique.contains(r) {
            false
        } else {
            unique.push(r.clone());
            true
        }
    });
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// One row of a Profile selection with its explicit compensation side.
#[derive(Clone, Debug)]
pub struct ProfileContourPick {
    pub geometry: artwork::GeometryPick,
    pub side: ContourSide,
    pub traversal: Option<TraversalDirection>,
}

/// Replace a Profile operation's contour selection. Sides are stored
/// explicitly per contour (the entry's suggested side is only advisory), and
/// on-contour rows require an explicit traversal direction.
pub fn set_contour_selection(
    job: &CamJobV5,
    operation_id: &str,
    contours: &[ProfileContourPick],
) -> Result<CommandOutcome> {
    let catalogue = artwork::inspect_artwork(job)?;
    let mut bound = Vec::with_capacity(contours.len());
    for (index, pick) in contours.iter().enumerate() {
        if pick.geometry.kind != GeometryRefKind::ClosedContour {
            return Err(command_error(format!(
                "operation '{operation_id}' contours[{index}] must be a closed contour; '{}' in item '{}' is a {}",
                pick.geometry.local_geometry_id,
                pick.geometry.artwork_item_id.0,
                kind_name(pick.geometry.kind)
            )));
        }
        if pick.side == ContourSide::On && pick.traversal.is_none() {
            return Err(command_error(format!(
                "operation '{operation_id}' contours[{index}] is on-contour and requires an explicit traversal direction"
            )));
        }
        bound.push(ProfileContourV5 {
            geometry: bind_pick(
                &catalogue,
                &pick.geometry,
                &format!("operation '{operation_id}' contours[{index}]"),
            )?
            .reference
            .clone(),
            side: pick.side,
            traversal: pick.traversal,
        });
    }
    let index = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    match &mut candidate.operations[index].settings {
        OperationSettingsV5::Profile(settings) => settings.contours = bound,
        _ => {
            return Err(command_error(format!(
                "operation '{operation_id}' is not a profile operation"
            )));
        }
    }
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// Replace the ordered chain selection for a knife or pen operation.
pub fn set_chain_selection(
    job: &CamJobV5,
    operation_id: &str,
    chains: &[artwork::GeometryPick],
) -> Result<CommandOutcome> {
    let catalogue = artwork::inspect_artwork(job)?;
    let operation = operation_index(job, operation_id)?;
    let plot = matches!(
        job.operations[operation].settings,
        OperationSettingsV5::CenterlinePlot(_)
    );
    let mut bound = Vec::with_capacity(chains.len());
    for (index, pick) in chains.iter().enumerate() {
        if pick.kind != GeometryRefKind::Centerline {
            return Err(command_error(format!(
                "operation '{operation_id}' chains[{index}] must be a centerline; '{}' in item '{}' is a {}",
                pick.local_geometry_id,
                pick.artwork_item_id.0,
                kind_name(pick.kind)
            )));
        }
        let entry = bind_pick(
            &catalogue,
            pick,
            &format!("operation '{operation_id}' chains[{index}]"),
        )?;
        if plot && entry.is_undrawable_plot_path() {
            return Err(command_error(format!(
                "Plot chain '{}' has no drawable path",
                entry.wire_id
            )));
        }
        bound.push(entry.reference.clone());
    }
    let mut candidate = job.clone();
    match &mut candidate.operations[operation].settings {
        OperationSettingsV5::CenterlinePlot(settings) => settings.chains = bound,
        OperationSettingsV5::DragKnife(settings) => settings.chains = bound,
        _ => {
            return Err(command_error(format!(
                "operation '{operation_id}' does not accept centerline chains"
            )));
        }
    }
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// Clean an existing plot selection without rebinding its references. A stale
/// reference still needs its own repair even when its local ID is reused.
pub fn remove_undrawable_plot_paths(job: &CamJobV5, operation_id: &str) -> Result<CommandOutcome> {
    let operation = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    let OperationSettingsV5::CenterlinePlot(settings) =
        &mut candidate.operations[operation].settings
    else {
        return Err(command_error("Select a Centerline Plot operation"));
    };
    let catalogue = artwork::inspect_artwork(job)?;
    let undrawable: std::collections::HashSet<_> = catalogue
        .items
        .iter()
        .flat_map(|item| &item.entries)
        .filter(|entry| entry.is_undrawable_plot_path())
        .map(|entry| &entry.reference)
        .collect();
    settings
        .chains
        .retain(|reference| !undrawable.contains(reference));
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// Replace one drill operation's marker-point selection wholesale. The picks
/// bind the owning items' current source revisions, so a later content change
/// leaves them dangling until explicitly repaired — the same contract as the
/// component, contour and chain selections.
pub fn set_point_selection(
    job: &CamJobV5,
    operation_id: &str,
    points: &[artwork::GeometryPick],
) -> Result<CommandOutcome> {
    let catalogue = artwork::inspect_artwork(job)?;
    let mut bound = Vec::with_capacity(points.len());
    for (index, pick) in points.iter().enumerate() {
        if pick.kind != GeometryRefKind::Point {
            return Err(command_error(format!(
                "operation '{operation_id}' points[{index}] must be a marker point; '{}' in item '{}' is a {}",
                pick.local_geometry_id,
                pick.artwork_item_id.0,
                kind_name(pick.kind)
            )));
        }
        bound.push(
            bind_point_pick(
                &catalogue,
                pick,
                &format!("operation '{operation_id}' points[{index}]"),
            )?
            .0,
        );
    }
    let index = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    match &mut candidate.operations[index].settings {
        OperationSettingsV5::Drill(settings) => settings.points = bound,
        _ => {
            return Err(command_error(format!(
                "operation '{operation_id}' is not a drill operation"
            )));
        }
    }
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

/// Resolve one point pick against the combined catalogue, binding the item's
/// current source revision. Points live in their own entry list, so the
/// shared contour/chain [`bind_pick`] cannot address them.
fn bind_point_pick(
    catalogue: &artwork::CombinedCatalogue,
    pick: &artwork::GeometryPick,
    context: &str,
) -> Result<(GeometryRef, String)> {
    let item = catalogue.item(&pick.artwork_item_id).ok_or_else(|| {
        command_error(format!(
            "{context} addresses unknown artwork item '{}'",
            pick.artwork_item_id.0
        ))
    })?;
    if let Some(detail) = &item.import_error {
        return Err(command_error(format!(
            "{context} addresses artwork item '{}' whose content failed to import: {detail}",
            pick.artwork_item_id.0
        )));
    }
    let entry = item
        .point_entries
        .iter()
        .find(|entry| entry.reference.local_geometry_id == pick.local_geometry_id)
        .ok_or_else(|| {
            command_error(format!(
                "{context} addresses unknown marker point '{}' in artwork item '{}'",
                pick.local_geometry_id, pick.artwork_item_id.0
            ))
        })?;
    Ok((entry.reference.clone(), entry.source_fingerprint.clone()))
}

/// Which anchor of an operation a [`reattach_anchor`] call addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorTarget {
    Start,
    /// The n-th manual tab anchor of a profile operation.
    Tab(usize),
}
/// Reattach one existing anchor onto explicitly picked geometry: the command
/// binds the item's current source revision and the geometry's current
/// fingerprint, keeping the stored fraction unless a replacement in `[0,1)`
/// is supplied. The target must be addressed explicitly — there is no
/// nearest-contour repair — and introducing a brand-new anchor is an
/// operation-settings edit, not a reattachment.
pub fn reattach_anchor(
    job: &CamJobV5,
    operation_id: &str,
    target: AnchorTarget,
    pick: &artwork::GeometryPick,
    fraction: Option<f64>,
) -> Result<CommandOutcome> {
    if let Some(fraction) = fraction
        && !(0. ..1.).contains(&fraction)
    {
        return Err(command_error(
            "the replacement anchor fraction must lie in [0,1)",
        ));
    }
    if pick.kind == GeometryRefKind::FilledComponent {
        return Err(command_error(format!(
            "operation '{operation_id}' anchors address closed contours or chains; '{}' is a filled component",
            pick.local_geometry_id
        )));
    }
    let catalogue = artwork::inspect_artwork(job)?;
    let entry = bind_pick(
        &catalogue,
        pick,
        &format!("operation '{operation_id}' anchor"),
    )?;
    let index = operation_index(job, operation_id)?;
    let mut candidate = job.clone();
    let rebuild = |anchor: &mut ContourAnchorV5| {
        anchor.geometry = entry.reference.clone();
        anchor.source_geometry_fingerprint = entry.source_fingerprint.clone();
        if let Some(fraction) = fraction {
            anchor.fraction_along_source_contour = fraction;
        }
    };
    match &mut candidate.operations[index].settings {
        OperationSettingsV5::Profile(settings) => {
            let anchor = match target {
                AnchorTarget::Start => match &mut settings.start {
                    StartSelectionV5::Anchor(anchor) => anchor.as_mut(),
                    StartSelectionV5::Automatic => {
                        return Err(command_error(format!(
                            "operation '{operation_id}' has no anchor start to reattach"
                        )));
                    }
                },
                AnchorTarget::Tab(position) => {
                    manual_tab_anchor(settings, position).ok_or_else(|| {
                        command_error(format!(
                            "operation '{operation_id}' has no manual tab anchor {position}"
                        ))
                    })?
                }
            };
            rebuild(anchor);
        }
        OperationSettingsV5::DragKnife(settings) => {
            if target != AnchorTarget::Start {
                return Err(command_error(format!(
                    "operation '{operation_id}' has no tab anchors"
                )));
            }
            match &mut settings.start {
                StartSelectionV5::Anchor(anchor) => rebuild(anchor.as_mut()),
                StartSelectionV5::Automatic => {
                    return Err(command_error(format!(
                        "operation '{operation_id}' has no anchor start to reattach"
                    )));
                }
            }
        }
        _ => {
            return Err(command_error(format!(
                "operation '{operation_id}' has no reattachable anchors"
            )));
        }
    }
    CommandOutcome::commit(
        candidate,
        vec![AffectedEntity::Operation(operation_id.into())],
    )
}

fn manual_tab_anchor(
    settings: &mut ProfileSettingsV5,
    position: usize,
) -> Option<&mut ContourAnchorV5> {
    let tabs = settings.tabs.as_mut()?;
    let TabPlacementV5::Manual { anchors } = &mut tabs.placement else {
        return None;
    };
    anchors.get_mut(position)
}

/// Per-side fit margins in setup millimeters; all sides nonnegative.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FitStockMargins {
    pub min_x_mm: f64,
    pub max_x_mm: f64,
    pub min_y_mm: f64,
    pub max_y_mm: f64,
}

#[derive(Clone, Debug)]
pub struct FitStockRequest {
    /// Explicit item IDs to fit; hidden or locked items participate when
    /// explicitly included (visibility is workspace state).
    pub item_ids: Vec<ArtworkItemId>,
    pub margins: FitStockMargins,
}

/// A proposed stock rectangle: the placed geometry bounds of the requested
/// items expanded by the margins. Proposing never changes the document.
#[derive(Clone, Debug, PartialEq)]
pub struct FitStockProposal {
    pub rect: RectXY,
}

/// Compute the fit-stock proposal (plan section 22.4). Every listed item
/// must exist and import cleanly; a job whose listed items carry no placed
/// geometry has nothing to fit.
pub fn propose_fit_stock(job: &CamJobV5, request: &FitStockRequest) -> Result<FitStockProposal> {
    let margins = request.margins;
    for (value, name) in [
        (margins.min_x_mm, "min_x_mm"),
        (margins.max_x_mm, "max_x_mm"),
        (margins.min_y_mm, "min_y_mm"),
        (margins.max_y_mm, "max_y_mm"),
    ] {
        if !value.is_finite() || value < 0. {
            return Err(command_error(format!(
                "fit-stock margin {name} must be finite and nonnegative"
            )));
        }
    }
    if request.item_ids.is_empty() {
        return Err(command_error(
            "fit stock requires at least one artwork item",
        ));
    }
    let catalogue = artwork::inspect_artwork(job)?;
    for id in &request.item_ids {
        let item = catalogue.item(id).ok_or_else(|| {
            command_error(format!(
                "fit stock addresses unknown artwork item '{}'",
                id.0
            ))
        })?;
        if let Some(detail) = &item.import_error {
            return Err(command_error(format!(
                "artwork item '{}' failed to import, so its bounds are unknown: {detail}",
                id.0
            )));
        }
    }
    let bounds = catalogue.placed_bounds(&request.item_ids)?;
    Ok(FitStockProposal {
        rect: RectXY {
            min_x_mm: bounds.min_x_mm - margins.min_x_mm,
            min_y_mm: bounds.min_y_mm - margins.min_y_mm,
            width_mm: (bounds.max_x_mm - bounds.min_x_mm) + margins.min_x_mm + margins.max_x_mm,
            length_mm: (bounds.max_y_mm - bounds.min_y_mm) + margins.min_y_mm + margins.max_y_mm,
        },
    })
}

/// Apply a stock rectangle to the setup. This is the commit half of fit
/// stock (or any explicit stock edit): physical stock changes only here.
pub fn apply_stock_rectangle(job: &CamJobV5, rect: RectXY) -> Result<CommandOutcome> {
    let mut candidate = job.clone();
    candidate.setup.stock.xy = Some(rect);
    CommandOutcome::commit(candidate, vec![AffectedEntity::Setup])
}

// ---------------------------------------------------------------------------
// Stock anchoring and the outside-stock report (W5 in the field-test plan).
//
// A stock rectangle is an absolute rectangle in setup coordinates, so
// resizing it is also a decision about *where* it sits. Artwork is never
// moved by any of this: only the stock rectangle moves, and geometry that
// ends up outside it is reported rather than relocated.
// ---------------------------------------------------------------------------

/// Which point of the stock rectangle stays put when its size changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockAnchor {
    /// The minimum corner never moves. This is what the fields have always
    /// done, so a saved job keeps its meaning.
    #[default]
    MinCorner,
    /// The rectangle's own centre never moves.
    Centre,
    /// The placed artwork stays centred in the stock.
    ArtworkBounds,
}

impl StockAnchor {
    pub const ALL: [Self; 3] = [Self::MinCorner, Self::Centre, Self::ArtworkBounds];
    /// Short UI label naming the point that stays still.
    pub fn label(self) -> &'static str {
        match self {
            Self::MinCorner => "Min corner",
            Self::Centre => "Stock centre",
            Self::ArtworkBounds => "Artwork bounds",
        }
    }
    pub fn help(self) -> &'static str {
        match self {
            Self::MinCorner => "Changing width or length keeps stock (min X, min Y) where it is.",
            Self::Centre => {
                "Changing width or length keeps the stock rectangle's own centre; the minimum corner follows."
            }
            Self::ArtworkBounds => {
                "Changing width or length keeps the placed artwork centred in the stock. The artwork never moves; the stock rectangle does."
            }
        }
    }
}

/// One artwork item's placed extent in setup coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtworkExtent {
    pub id: ArtworkItemId,
    pub name: String,
    /// `None` when the item imports cleanly but places no geometry.
    pub bounds: Option<SetupBounds>,
}

/// The placed extent of every item, in document order. An item whose content
/// fails to import is resolved state, not an error: it simply has no bounds.
pub fn artwork_extents(job: &CamJobV5) -> Result<Vec<ArtworkExtent>> {
    let catalogue = artwork::inspect_artwork(job)?;
    Ok(job
        .artwork
        .iter()
        .map(|item| ArtworkExtent {
            id: item.id.clone(),
            name: item.name.clone(),
            bounds: catalogue.item(&item.id).and_then(|item| {
                item.entries
                    .iter()
                    .fold(None, |bounds: Option<SetupBounds>, entry| {
                        Some(match bounds {
                            Some(bounds) => bounds.union(entry.bounds),
                            None => entry.bounds,
                        })
                    })
            }),
        })
        .collect())
}

/// Place a resized stock rectangle at its anchor.
///
/// `requested` is the rectangle the editor fields describe: its size is
/// authoritative and its minimum corner is whatever the fields still carried.
/// The anchor decides where the resized rectangle sits, using the stock
/// rectangle from before the edit and (for [`StockAnchor::ArtworkBounds`]) the
/// placed artwork bounds. With no reference to anchor against, the requested
/// rectangle is returned unchanged.
pub fn anchor_stock_rectangle(
    requested: RectXY,
    previous: Option<RectXY>,
    anchor: StockAnchor,
    artwork: Option<SetupBounds>,
) -> RectXY {
    let rect_centre = |r: RectXY| (r.min_x_mm + r.width_mm / 2., r.min_y_mm + r.length_mm / 2.);
    let bounds_centre = |b: SetupBounds| {
        (
            (b.min_x_mm + b.max_x_mm) / 2.,
            (b.min_y_mm + b.max_y_mm) / 2.,
        )
    };
    let centre = match anchor {
        StockAnchor::MinCorner => return requested,
        StockAnchor::Centre => previous.map(rect_centre).unwrap_or(rect_centre(requested)),
        StockAnchor::ArtworkBounds => artwork
            .map(bounds_centre)
            .or_else(|| previous.map(rect_centre))
            .unwrap_or(rect_centre(requested)),
    };
    RectXY {
        min_x_mm: centre.0 - requested.width_mm / 2.,
        min_y_mm: centre.1 - requested.length_mm / 2.,
        width_mm: requested.width_mm,
        length_mm: requested.length_mm,
    }
}

/// One artwork item that reaches past the stock rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct StockOverflow {
    pub item: ArtworkItemId,
    pub name: String,
    /// The stock side the item passes, and by how much (positive outward).
    pub side: &'static str,
    pub overhang_mm: f64,
}

/// The worst way one placed item passes the stock rectangle, or `None` when
/// it is inside. An item that only touches an edge counts as inside: tangent
/// contact is legal.
pub fn stock_overhang(bounds: SetupBounds, stock: RectXY) -> Option<(&'static str, f64)> {
    [
        ("min X", stock.min_x_mm - bounds.min_x_mm),
        ("max X", bounds.max_x_mm - (stock.min_x_mm + stock.width_mm)),
        ("min Y", stock.min_y_mm - bounds.min_y_mm),
        (
            "max Y",
            bounds.max_y_mm - (stock.min_y_mm + stock.length_mm),
        ),
    ]
    .into_iter()
    .filter(|(_, overhang)| *overhang > 0.)
    .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Which items lie outside the stock rectangle, and by how much. An item that
/// only touches an edge counts as inside: tangent contact is legal.
pub fn artwork_outside_stock(job: &CamJobV5) -> Result<Vec<StockOverflow>> {
    let Some(stock) = job.setup.stock.xy else {
        return Ok(vec![]);
    };
    let mut overflow = vec![];
    for extent in artwork_extents(job)? {
        let Some(bounds) = extent.bounds else {
            continue;
        };
        if let Some((side, overhang_mm)) = stock_overhang(bounds, stock) {
            overflow.push(StockOverflow {
                item: extent.id,
                name: extent.name,
                side,
                overhang_mm,
            });
        }
    }
    Ok(overflow)
}

/// The outside-stock findings as located issues naming every offending item.
/// The field path is `setup.stock.xy`, so a surface can route the user to the
/// stock fields and the anchor or fit action that resolves it. Nothing here
/// moves the artwork.
pub fn stock_overlap_issues(job: &CamJobV5) -> Result<Vec<LocatedDiagnostic>> {
    Ok(artwork_outside_stock(job)?
        .into_iter()
        .map(|overflow| LocatedDiagnostic {
            code: "STOCK_ARTWORK_OUTSIDE".into(),
            message: format!(
                "artwork '{}' lies {:.3} mm outside the stock past {}; fit the stock to the artwork or pick a stock anchor that re-centres it. The artwork itself is never moved.",
                overflow.name, overflow.overhang_mm, overflow.side
            ),
            operation_id: None,
            tool_id: None,
            field_path: Some("setup.stock.xy".into()),
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Operation-list commands (plan section 22.4 order edits and the GUI7c
// ordered-preparation slice). These are the single shared implementation of
// operation ordering, enablement and creation: the UI applies them like any
// other document command instead of maintaining its own validator.
// ---------------------------------------------------------------------------

/// Operation kinds a document command can append. A new operation only binds
/// the tool snapshot and the canonical height references: every machining
/// value (including a profile's contour selection, sides, tabs and entries)
/// stays unset until the user states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewOperationKind {
    CenterlinePlot,
    Pocket,
    FlatVcarve,
    Face,
    Profile,
    DragKnife,
    Drill,
}

impl NewOperationKind {
    pub fn default_name(self) -> &'static str {
        match self {
            Self::Pocket => "Pocket",
            Self::FlatVcarve => "Flat V-carve",
            Self::Face => "Face",
            Self::Profile => "Profile",
            Self::DragKnife => "Drag knife",
            Self::CenterlinePlot => "Centerline Plot",
            Self::Drill => "Drill",
        }
    }
}

/// Append an independent job-tool snapshot, never reusing or overwriting an
/// existing tool.
fn push_job_tool(job: &mut CamJobV5, prefix: &str, name: &str) -> String {
    let mut id = prefix.to_owned();
    let mut suffix = 2;
    while job.tools.iter().any(|tool| tool.id == id) {
        id = format!("{prefix}-{suffix}");
        suffix += 1;
    }
    job.tools.push(super::JobToolV5 {
        id: id.clone(),
        name: name.into(),
        geometry: None,
        assembly: Default::default(),
        capabilities: Default::default(),
        library_origin: None,
    });
    id
}

/// Unset milling values shared by the created assignments: nothing about the
/// cutter's cutting data is invented, only the tool reference is bound.
fn new_milling_assignment(tool_id: String) -> super::MillingAssignmentV5 {
    super::MillingAssignmentV5 {
        tool_id,
        spindle_rpm: None,
        spindle_direction: None,
        cutting_feed_mm_min: None,
        plunge_feed_mm_min: None,
        max_stepdown_mm: None,
        stepover_mm: None,
        applied_profile: None,
    }
}

/// Append one operation with its own job-tool snapshot(s) (canonical defaults
/// mirrored from the ui-8 sequence surface: heights rest at their zero-offset
/// references and every machining value stays unset until edited).
///
/// Adding a drag-knife operation also interprets the existing artwork as
/// centerlines: filled source bytes stay filled, and the operation's own
/// selection starts empty, so nothing is assigned implicitly.
pub fn add_operation(
    job: &CamJobV5,
    kind: NewOperationKind,
    id: &str,
    name: &str,
) -> Result<CommandOutcome> {
    if job.operations.iter().any(|operation| operation.id == id) {
        return Err(command_error(format!(
            "operation ID '{id}' is already in use"
        )));
    }
    let mut candidate = job.clone();
    let mut affected = vec![];
    let zero_top = crate::project::HeightRef {
        reference: crate::project::HeightReference::StockTop,
        offset_mm: 0.,
    };
    let settings = match kind {
        NewOperationKind::Pocket => {
            let tool = push_job_tool(&mut candidate, "endmill", "Endmill");
            affected.push(AffectedEntity::JobTool(tool.clone()));
            OperationSettingsV5::Pocket(super::PocketSettingsV5 {
                components: vec![],
                assignment: new_milling_assignment(tool),
                top: zero_top.clone(),
                bottom: crate::project::HeightRef {
                    reference: crate::project::HeightReference::OperationTop,
                    offset_mm: 0.,
                },
                direction: None,
                wall_allowance_mm: Some(0.),
                finish_walls: false,
                finish_feed_mm_min: None,
                entry: Default::default(),
                lead_in: Default::default(),
                lead_out: Default::default(),
                limits: Default::default(),
            })
        }
        NewOperationKind::Face => {
            let tool = push_job_tool(&mut candidate, "endmill", "Endmill");
            affected.push(AffectedEntity::JobTool(tool.clone()));
            OperationSettingsV5::Face(super::FaceSettingsV5 {
                area: crate::project::FaceArea::EntireStock,
                margins: Default::default(),
                entry: Default::default(),
                entry_overrun_mm: None,
                exit_overrun_mm: None,
                top: zero_top.clone(),
                bottom: zero_top.clone(),
                stepdown_mm: None,
                stepover_mm: None,
                pass_angle_deg: None,
                pattern: Default::default(),
                assignment: new_milling_assignment(tool),
            })
        }
        NewOperationKind::FlatVcarve => {
            let endmill = push_job_tool(&mut candidate, "endmill", "Endmill");
            let vbit = push_job_tool(&mut candidate, "vbit", "V-bit target");
            affected.push(AffectedEntity::JobTool(endmill.clone()));
            affected.push(AffectedEntity::JobTool(vbit.clone()));
            OperationSettingsV5::FlatVcarve(super::FlatVcarveSettingsV5 {
                components: vec![],
                // A new carve starts as the combined endmill + V-bit program
                // the operator intends to run, with the quality targets a
                // fresh carve is expected to hold: no wall allowance, a
                // 0.1 mm floor ridge and detail residual, and roughing that
                // clears from the deepest region. Cutter geometry, feeds and
                // depths stay unset until edited.
                mode: crate::project::FlatVcarveMode::Combined,
                endmill: new_milling_assignment(endmill),
                vbit: new_milling_assignment(vbit),
                top: Default::default(),
                max_depth_mm: None,
                wall_allowance_mm: Some(0.),
                max_floor_ridge_mm: Some(0.1),
                max_detail_residual_mm: Some(0.1),
                rough: Some(crate::project::FlatVcarveRoughSettings {
                    strategy: crate::pocket::ClearingStrategy::DeepestRegion,
                    ..Default::default()
                }),
                finish: Some(crate::vcarve::VBitPlanningSettings::new_combined()),
            })
        }
        NewOperationKind::Profile => {
            let tool = push_job_tool(&mut candidate, "endmill", "Endmill");
            affected.push(AffectedEntity::JobTool(tool.clone()));
            OperationSettingsV5::Profile(super::ProfileSettingsV5 {
                contours: vec![],
                assignment: new_milling_assignment(tool),
                top: zero_top.clone(),
                bottom: zero_top.clone(),
                stepdown_mm: None,
                through_cut_allowance_mm: None,
                direction: None,
                order: Default::default(),
                start: Default::default(),
                finish: Default::default(),
                entry: Default::default(),
                lead_in: Default::default(),
                lead_out: Default::default(),
                tabs: None,
            })
        }
        NewOperationKind::DragKnife => {
            let tool = push_job_tool(&mut candidate, "knife-tool", "Drag knife");
            affected.push(AffectedEntity::JobTool(tool.clone()));
            // Adding a knife no longer reinterprets the artwork: every item
            // already publishes its subpaths as centrelines, and the
            // operation's own chain selection decides what gets cut.
            OperationSettingsV5::DragKnife(super::DragKnifeSettingsV5 {
                chains: vec![],
                assignment: super::KnifeAssignmentV5 {
                    tool_id: tool,
                    cutting_feed_mm_min: None,
                    plunge_feed_mm_min: None,
                    swivel_feed_mm_min: None,
                    max_stepdown_mm: None,
                    applied_profile: None,
                },
                top: Default::default(),
                bottom: Default::default(),
                stepdown_mm: None,
                swivel_depth_mm: None,
                corner_threshold_deg: None,
                through_cut_allowance_mm: None,
                start: Default::default(),
                closure_overlap_mm: None,
                alignment: Default::default(),
                path_simplification_mm: None,
            })
        }
        NewOperationKind::CenterlinePlot => {
            let tool_id = push_job_tool(&mut candidate, "pen", "Pen");
            candidate.tools.last_mut().expect("just appended").geometry =
                Some(crate::project::ToolGeometry::Pen);
            affected.push(AffectedEntity::JobTool(tool_id.clone()));
            OperationSettingsV5::CenterlinePlot(super::PlotSettingsV5 {
                chains: vec![],
                tool_id,
                compression_mm: 0.,
                applied_profile: None,
                closure_gap_mm: 0.,
                preferred_move_mm: 0.1,
                draw_feed_mm_min: None,
                lower_feed_mm_min: None,
            })
        }
        NewOperationKind::Drill => {
            let tool = push_job_tool(&mut candidate, "drill", "Drill");
            affected.push(AffectedEntity::JobTool(tool.clone()));
            // A fresh drill reads as a through hole (bottom at the stock
            // bottom, tip-referenced) that retracts 2 mm above the stock top;
            // feeds, the peck strategy and the point selection stay unset
            // until edited.
            OperationSettingsV5::Drill(super::DrillSettingsV5 {
                points: vec![],
                assignment: new_milling_assignment(tool),
                top: zero_top.clone(),
                bottom: crate::project::HeightRef {
                    reference: crate::project::HeightReference::StockBottom,
                    offset_mm: 0.,
                },
                retract_height: crate::project::HeightRef {
                    reference: crate::project::HeightReference::StockTop,
                    offset_mm: 2.,
                },
                depth_reference: Default::default(),
                breakthrough_extra_mm: None,
                peck: None,
                dwell_at_bottom_s: None,
                hole_order: Default::default(),
                warn_drill_exceeds_marker: false,
            })
        }
    };
    candidate.operations.push(super::OperationV5 {
        id: id.into(),
        name: name.into(),
        enabled: true,
        settings,
    });
    affected.push(AffectedEntity::Operation(id.into()));
    CommandOutcome::commit(candidate, affected)
}

/// Remove one operation. Artwork, stock, tools and machine settings are
/// untouched: the job stays saveable with no operation, and the retained
/// tools become reusable snapshots rather than silently deleted data.
pub fn remove_operation(job: &CamJobV5, id: &str) -> Result<CommandOutcome> {
    let index = operation_index(job, id)?;
    let mut candidate = job.clone();
    candidate.operations.remove(index);
    CommandOutcome::commit(candidate, vec![AffectedEntity::Operation(id.into())])
}

/// Enable or disable one operation without changing any other field. A
/// disabled operation is excluded from every scope; its dependents then see
/// the missing published outputs.
pub fn set_operation_enabled(job: &CamJobV5, id: &str, enabled: bool) -> Result<CommandOutcome> {
    let index = operation_index(job, id)?;
    let mut candidate = job.clone();
    candidate.operations[index].enabled = enabled;
    CommandOutcome::commit(candidate, vec![AffectedEntity::Operation(id.into())])
}

/// Move one operation to an explicit zero-based position. No other operation
/// moves, and the caller decides how to repair a reordered dependency.
pub fn move_operation(job: &CamJobV5, id: &str, to_index: usize) -> Result<CommandOutcome> {
    let index = operation_index(job, id)?;
    if to_index >= job.operations.len() {
        return Err(command_error(format!(
            "cannot move '{id}' to position {to_index}; the document has {} operations",
            job.operations.len()
        )));
    }
    if index == to_index {
        return CommandOutcome::commit(job.clone(), vec![AffectedEntity::Operation(id.into())]);
    }
    let mut candidate = job.clone();
    let moved = candidate.operations.remove(index);
    candidate.operations.insert(to_index, moved);
    CommandOutcome::commit(candidate, vec![AffectedEntity::Operation(id.into())])
}

/// Rename one operation. Display names never enter a machining identity, so
/// this cannot stale a generated plan by itself.
pub fn rename_operation(job: &CamJobV5, id: &str, name: &str) -> Result<CommandOutcome> {
    let index = operation_index(job, id)?;
    let mut candidate = job.clone();
    candidate.operations[index].name = name.into();
    CommandOutcome::commit(candidate, vec![AffectedEntity::Operation(id.into())])
}

/// Duplicate one operation, and only the tool snapshots it still refers to.
/// The copy is inserted directly after its source and starts with the same
/// settings; the caller bounds how many operations a document may carry.
pub fn duplicate_operation(job: &CamJobV5, id: &str, new_id: &str) -> Result<CommandOutcome> {
    if job
        .operations
        .iter()
        .any(|operation| operation.id == new_id)
    {
        return Err(command_error(format!(
            "operation ID '{new_id}' is already in use"
        )));
    }
    let index = operation_index(job, id)?;
    let mut candidate = job.clone();
    let mut copy = candidate.operations[index].clone();
    copy.id = new_id.into();
    copy.name = format!("{} copy", candidate.operations[index].name);
    // The copy keeps referring to the same job-tool snapshots: duplicating an
    // operation is not a tool-library edit.
    candidate.operations.insert(index + 1, copy);
    CommandOutcome::commit(candidate, vec![AffectedEntity::Operation(new_id.into())])
}
