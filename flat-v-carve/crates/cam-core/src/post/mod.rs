//! M6 linear LinuxCNC output, with explicit machine contracts and numeric
//! readback. No filesystem, machine connection, or arbitrary G-code templates.
pub mod grbl;
pub mod holder;
pub mod machine;
pub mod motion_profile;
mod profile;
mod reader;
pub mod sequence;
#[cfg(test)]
mod tests;
pub use holder::{CATALOGUE, CatalogueEntry, HolderSegment, HolderSelection, catalogue_entry};
pub use profile::*;

use crate::{
    geometry::{Diagnostic, Result},
    job::VcarveInput,
    motion::{Motion, MotionKind, Position},
    vcarve::{AuthenticatedPlan, CombinedPlan},
    verification::{
        StockVerification, VerificationOptions, VerificationReport, VerificationStatus,
        bind_plan_report, verify_emitted_motions, verify_motions,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramLayout {
    Combined,
    PerTool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub filename: String,
    pub gcode: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct ProgramEvidence {
    pub filename: String,
    pub sha256: String,
    pub motion_count: usize,
    pub clearance_link_count: usize,
    /// Post-M6 positioning with an initially unknown position. Its safety is
    /// established by the declared machine contract, outside M5 stock bounds.
    pub contract_positioning_blocks: usize,
    pub tool_changes: usize,
    pub prerequisites: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct ExportReport {
    pub artifact_kind: String,
    pub schema_version: u32,
    pub engine_version: String,
    pub status: VerificationStatus,
    pub profile: LinuxCncProfile,
    pub profile_fingerprint: String,
    pub layout: ProgramLayout,
    pub machine_z_offset_mm: f64,
    /// At least the profile precision; increased when needed to preserve motion.
    pub output_decimal_places: usize,
    pub plan_verification: VerificationReport,
    pub emitted_verification: Option<StockVerification>,
    pub emitted_motion_fingerprint: Option<String>,
    pub programs: Vec<ProgramEvidence>,
    pub diagnostics: Vec<Diagnostic>,
    pub limitations: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct ExportResult {
    /// Empty whenever verification fails or is inconclusive.
    pub programs: Vec<Program>,
    pub report: ExportReport,
}
pub(super) fn error(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message).at_stage("postprocessor")
}
fn hash(v: &impl Serialize) -> Result<String> {
    crate::plan_hash::hash(v).map_err(|e| error("POST_JSON", e.to_string()))
}
pub(super) fn rounded(v: f64, places: usize) -> f64 {
    format!("{v:.places$}")
        .parse()
        .expect("finite formatted number")
}
pub(super) fn machine_position(p: Position, profile: &LinuxCncProfile, offset: f64) -> Position {
    Position {
        x: rounded(p.x, profile.decimal_places),
        y: rounded(p.y, profile.decimal_places),
        z: rounded(p.z + offset, profile.decimal_places),
    }
}
fn stock_position(p: Position, offset: f64) -> Position {
    Position {
        z: p.z - offset,
        ..p
    }
}
fn xyz(p: Position, places: usize) -> String {
    format!("X{:.places$} Y{:.places$} Z{:.places$}", p.x, p.y, p.z)
}
fn scalar(v: f64) -> Result<String> {
    // Preserve feeds exactly, independently of coordinate precision.
    if !v.is_finite() || !(0.000001..=1_000_000.).contains(&v) {
        return Err(error(
            "POST_NUMBER_RANGE",
            "feeds and spindle speeds must be within 0.000001..=1000000",
        ));
    }
    Ok(v.to_string())
}
pub(super) struct Stage<'a> {
    pub role: &'static str,
    pub id: &'a str,
    pub motions: &'a [Motion],
    pub spindle: f64,
}
struct ProgramReadback {
    programs: Vec<Program>,
    endmill: Vec<Motion>,
    vbit: Vec<Motion>,
    evidence: Vec<ProgramEvidence>,
}
pub(crate) struct SourcePlan<'a> {
    pub input: &'a VcarveInput,
    pub input_fingerprint: &'a str,
    pub motion_fingerprint: &'a str,
    pub endmill: &'a [Motion],
    pub vbit: &'a [Motion],
    pub incomplete: bool,
}
impl<'a> From<&'a CombinedPlan> for SourcePlan<'a> {
    fn from(plan: &'a CombinedPlan) -> Self {
        Self {
            input: &plan.endmill.input,
            input_fingerprint: &plan.input_fingerprint,
            motion_fingerprint: &plan.motion_fingerprint,
            endmill: &plan.endmill.motions,
            vbit: &plan.vbit_motions,
            incomplete: plan.analysis.finish_paths_expected != plan.analysis.finish_paths_executed
                || !plan.generation_issues.is_empty(),
        }
    }
}
fn stages<'a>(plan: &SourcePlan<'a>) -> Result<Vec<Stage<'a>>> {
    let spindle = |id: &str| {
        plan.input
            .tools
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.spindle_rpm)
            .ok_or_else(|| error("POST_SPINDLE", "tool spindle speed is required"))
    };
    Ok([
        Stage {
            role: "endmill",
            id: &plan.input.operation.endmill_id,
            motions: plan.endmill,
            spindle: spindle(&plan.input.operation.endmill_id)?,
        },
        Stage {
            role: "vbit",
            id: &plan.input.operation.vbit_id,
            motions: plan.vbit,
            spindle: spindle(&plan.input.operation.vbit_id)?,
        },
    ]
    .into_iter()
    .filter(|s| !s.motions.is_empty())
    .collect())
}
fn preserves_motions(stages: &[Stage<'_>], profile: &LinuxCncProfile, offset: f64) -> bool {
    stages.iter().all(|stage| {
        let mut start = machine_position(stage.motions[0].start, profile, offset);
        stage.motions.iter().all(|m| {
            let end = machine_position(m.end, profile, offset);
            let dot = (end.x - start.x) * (m.end.x - m.start.x)
                + (end.y - start.y) * (m.end.y - m.start.y)
                + (end.z - start.z) * (m.end.z - m.start.z);
            let valid = start != end
                && dot > 0.
                && (m.kind != MotionKind::Cut || start.xy() != end.xy())
                && (!matches!(
                    m.kind,
                    MotionKind::Approach
                        | MotionKind::Plunge
                        | MotionKind::Ramp
                        | MotionKind::RapidRetract
                ) || m.start.z == m.end.z
                    || start.z != end.z);
            start = end;
            valid
        })
    })
}
fn modal(lines: &mut Vec<String>, p: &LinuxCncProfile) -> Result<()> {
    let path_mode = match p.path_control {
        PathControl::ExactPath => "G61".to_string(),
        PathControl::Blend {
            tolerance_mm,
            naive_cam_tolerance_mm,
        } => {
            let p_word = scalar(tolerance_mm)?;
            match naive_cam_tolerance_mm.map(scalar) {
                Some(Ok(q_word)) => format!("G64 P{p_word} Q{q_word}"),
                Some(Err(e)) => return Err(e),
                None => format!("G64 P{p_word}"),
            }
        }
    };
    lines.extend([
        format!("G21 G17 G90 G94 G40 G80 {path_mode}"),
        p.work_offset.clone(),
        "G92.1".into(),
    ]);
    Ok(())
}
fn emit(
    plan: &SourcePlan<'_>,
    p: &LinuxCncProfile,
    stages: &[&Stage<'_>],
    filename: &str,
    offset: f64,
) -> Result<Program> {
    let mut lines = vec![
        "(CAM Linear LinuxCNC program; read export-report.json before use)".into(),
        format!(
            "(CAM Engine {}; profile {})",
            env!("CARGO_PKG_VERSION"),
            p.id
        ),
        format!("(CAM Plan {})", plan.motion_fingerprint),
        "(CAM Start ready for M6 under the profile startup and clearance contract)".into(),
    ];
    if filename == "vbit.ngc" && !plan.endmill.is_empty() {
        lines.push(
            "(CAM Prerequisite: endmill.ngc from this export must already have run on this stock)"
                .into(),
        );
    }
    lines.push("M5".into());
    lines.push("M9".into());
    modal(&mut lines, p)?;
    let mut previous_stage_end = p.program_start_position_mm;
    for stage in stages {
        let tool = p.tool(stage.id);
        lines.push(format!("(CAM Stage {}; tool {})", stage.role, stage.id));
        lines.push("M5".into());
        lines.push("M9".into());
        lines.push(format!("T{} M6", tool.tool_number));
        lines.push("M5".into());
        lines.push("M9".into());
        modal(&mut lines, p)?;
        if p.length_compensation == LengthCompensation::ToolTable {
            lines.push(format!("G43 H{}", tool.length_offset_number.unwrap()));
        }
        // Start the spindle before any XY travel so spin-up overlaps the safe
        // transit; the dwell still guarantees settling regardless of its length.
        let spindle = |lines: &mut Vec<String>| -> Result<()> {
            lines.push(format!(
                "{} S{}",
                match tool.spindle_direction {
                    SpindleDirection::Clockwise => "M3",
                    SpindleDirection::Counterclockwise => "M4",
                },
                scalar(stage.spindle)?
            ));
            lines.push(format!("G4 P{}", p.spindle_spinup_seconds));
            lines.push(
                match p.coolant {
                    Coolant::Off => "M9",
                    Coolant::Flood => "M8",
                    Coolant::Mist => "M7",
                }
                .into(),
            );
            Ok(())
        };
        // The contract applies after modal restoration and (if post-managed)
        // G43. Never infer the new tool-tip position from the old tool length.
        let mut current = p.returned_position(previous_stage_end);
        if let M6Return::SafeRetract {
            z_mm,
            transit_xy_mm,
        } = p.m6.return_position
        {
            lines.push(format!("G0 Z{z_mm:.places$}", places = p.decimal_places));
            spindle(&mut lines)?;
            lines.push(format!(
                "G0 {}",
                xyz(Position::new(transit_xy_mm, z_mm), p.decimal_places)
            ));
        } else {
            spindle(&mut lines)?;
        }
        let start = machine_position(stage.motions[0].start, p, offset);
        if current.z != start.z {
            lines.push(format!(
                "G0 Z{:.places$}",
                start.z,
                places = p.decimal_places
            ));
            current.z = start.z;
        }
        if current != start {
            lines.push(format!("G0 {}", xyz(start, p.decimal_places)));
        }
        for m in stage.motions {
            // Format once in xyz; avoid an intermediate format/parse/format.
            let end = Position {
                z: m.end.z + offset,
                ..m.end
            };
            let feed = match m.feed_mm_min {
                Some(v) => format!(" F{}", scalar(v)?),
                None => String::new(),
            };
            lines.push(format!(
                "{} {}{}",
                if m.kind.rapid() { "G0" } else { "G1" },
                xyz(end, p.decimal_places),
                feed
            ));
        }
        previous_stage_end = Some(machine_position(
            stage.motions.last().unwrap().end,
            p,
            offset,
        ));
    }
    lines.extend(["M5".into(), "M9".into(), "M2".into()]);
    if lines.iter().any(|l| l.len() > 240) {
        return Err(error(
            "POST_LINE_LENGTH",
            "an emitted block exceeds the 240-character limit",
        ));
    }
    Ok(Program {
        filename: filename.into(),
        gcode: lines.join("\n") + "\n",
    })
}

/// Authenticate and verify the original plan, emit, independently read the
/// numeric subset, compare every reconstructed segment, and verify actual
/// output coordinates in stock-top space. No failed output program is returned.
pub fn export_plan(
    plan: &CombinedPlan,
    profile: &LinuxCncProfile,
    layout: ProgramLayout,
    options: &VerificationOptions,
) -> Result<ExportResult> {
    export_authenticated_plan(
        &AuthenticatedPlan::from_plan(plan)?,
        profile,
        layout,
        options,
    )
}

/// Export a freshly authenticated immutable plan without JSON round-trips.
pub fn export_authenticated_plan(
    plan: &AuthenticatedPlan,
    profile: &LinuxCncProfile,
    layout: ProgramLayout,
    options: &VerificationOptions,
) -> Result<ExportResult> {
    export_source(SourcePlan::from(plan.plan()), profile, layout, options)
}
pub(crate) fn export_source(
    plan: SourcePlan<'_>,
    profile: &LinuxCncProfile,
    layout: ProgramLayout,
    options: &VerificationOptions,
) -> Result<ExportResult> {
    process(plan, profile, layout, options, None)
}
/// Recheck saved output bytes against the plan/profile. Comments never supply
/// motion metadata or authority; stage ordering and every block are checked.
pub fn verify_programs(
    plan: &CombinedPlan,
    profile: &LinuxCncProfile,
    layout: ProgramLayout,
    options: &VerificationOptions,
    programs: &[Program],
) -> Result<ExportReport> {
    Ok(process(
        SourcePlan::from(AuthenticatedPlan::from_plan(plan)?.plan()),
        profile,
        layout,
        options,
        Some(programs),
    )?
    .report)
}
fn process(
    plan: SourcePlan<'_>,
    profile: &LinuxCncProfile,
    layout: ProgramLayout,
    options: &VerificationOptions,
    supplied: Option<&[Program]>,
) -> Result<ExportResult> {
    let mut timing = crate::timing::Timer::new("M6 export");
    options.validate()?;
    if options
        .decimal_places
        .is_some_and(|n| n != profile.decimal_places)
    {
        return Err(error(
            "POST_PRECISION",
            "output precision is owned by the machine profile",
        ));
    }
    profile.validate(plan.input)?;
    let offset = profile.z_offset(plan.input)?;
    let mut original_options = options.clone();
    // Output rounding must happen AFTER stock-datum translation. Ordinary M5
    // stock-top decimal rounding is not interchangeable at rounding ties.
    original_options.decimal_places = None;
    let mut original = verify_motions(plan.input, plan.endmill, plan.vbit, &original_options)?;
    bind_plan_report(
        &mut original,
        plan.input_fingerprint,
        plan.motion_fingerprint,
        plan.incomplete,
    )?;
    timing.lap("original verification");
    let mut report = ExportReport {
        artifact_kind: "linuxcnc_export_report".into(), schema_version: 1,
        engine_version: env!("CARGO_PKG_VERSION").into(), status: original.status,
        profile: profile.clone(), profile_fingerprint: hash(profile)?, layout,
        machine_z_offset_mm: offset, output_decimal_places: profile.decimal_places, plan_verification: original,
        emitted_verification: None, emitted_motion_fingerprint: None, programs: vec![], diagnostics: vec![],
        limitations: vec![
            "Acceptance covers authenticated modeled stock and the exact emitted linear subset under the declared machine contract; it is not LinuxCNC simulation or physical-machine approval.".into(),
            "Operator startup position, active current-tool compensation, homing, stock datum, table height, zero XY rotation, safe clearance across fixtures, and M6 return behavior require machine setup. Hidden macro/probing motion and tool-table contents are not interpreted.".into(),
            "Per-tool files restore all required modes independently; V-bit rest machining still requires the matching endmill stock history. No G28/G30/G53 or probing positions are invented.".into(),
        ],
    };
    if let PathControl::Blend { tolerance_mm, .. } = profile.path_control {
        report.limitations.push(format!(
            "Path blending G64 is active: stock verification certifies the programmed path, but the machine may deviate from it by up to the {tolerance_mm} mm blend tolerance."
        ));
    }
    if report.status != VerificationStatus::Passed {
        return Ok(ExportResult {
            programs: vec![],
            report,
        });
    }
    let all_stages = stages(&plan)?;
    if all_stages.is_empty() {
        return Err(error("POST_EMPTY", "no executable motions"));
    }
    // Treat profile precision as the minimum. Preserve every segment and its
    // entry semantics before verification of the actual output coordinates.
    let mut output_profile = profile.clone();
    while output_profile.decimal_places < 9
        && !preserves_motions(&all_stages, &output_profile, offset)
    {
        output_profile.decimal_places += 1;
    }
    report.output_decimal_places = output_profile.decimal_places;
    if output_profile.decimal_places != profile.decimal_places {
        report.diagnostics.push(error("POST_PRECISION_INCREASED", format!(
            "Output precision increased from {} to {} decimal places to preserve all motions and required Z travel; no motions were discarded",
            profile.decimal_places, output_profile.decimal_places,
        )).warning());
    }
    let profile = &output_profile;
    let s = plan
        .input
        .endmill_planning
        .as_ref()
        .expect("validated planning settings");
    timing.lap("select output precision");
    let groups: Vec<(String, Vec<&Stage<'_>>)> = match layout {
        ProgramLayout::Combined => vec![("combined.ngc".into(), all_stages.iter().collect())],
        ProgramLayout::PerTool => all_stages
            .iter()
            .map(|s| (format!("{}.ngc", s.role), vec![s]))
            .collect(),
    };
    let result = (|| -> Result<ProgramReadback> {
        if supplied.is_some_and(|s| s.len() != groups.len()) {
            return Err(error(
                "POST_PROGRAM_SET",
                "program count differs from selected layout and nonempty stages",
            ));
        }
        let mut programs = vec![];
        let mut endmill = vec![];
        let mut vbit = vec![];
        let mut evidence = vec![];
        for (i, (filename, group)) in groups.iter().enumerate() {
            let program = match supplied {
                Some(s) => s[i].clone(),
                None => emit(&plan, profile, group, filename, offset)?,
            };
            if &program.filename != filename {
                return Err(error(
                    "POST_PROGRAM_SET",
                    "program filenames/order differ from the expected layout",
                ));
            }
            let read = reader::read(&program.gcode, profile, group, offset, s.clearance_z_mm)?;
            evidence.push(ProgramEvidence {
                filename: filename.clone(),
                sha256: format!("{:x}", Sha256::digest(program.gcode.as_bytes())),
                motion_count: read.motions.len(),
                clearance_link_count: read.clearance_links,
                contract_positioning_blocks: if matches!(
                    profile.m6.return_position,
                    M6Return::SafeRetract { .. }
                ) {
                    2 * group.len()
                } else {
                    0
                },
                tool_changes: group.len(),
                prerequisites: if filename == "vbit.ngc" && !plan.endmill.is_empty() {
                    vec!["Run endmill.ngc from this exact export on the same stock first.".into()]
                } else {
                    vec![]
                },
            });
            for m in read.motions {
                if m.tool_id == plan.input.operation.endmill_id {
                    endmill.push(m);
                } else {
                    vbit.push(m);
                }
            }
            programs.push(program);
        }
        Ok(ProgramReadback {
            programs,
            endmill,
            vbit,
            evidence,
        })
    })();
    let ProgramReadback {
        programs,
        endmill,
        vbit,
        evidence,
    } = match result {
        Ok(v) => v,
        Err(d) => {
            report.status = VerificationStatus::Failed;
            report.diagnostics.push(d);
            return Ok(ExportResult {
                programs: vec![],
                report,
            });
        }
    };
    timing.lap("emit and read back");
    let start = stock_position(
        machine_position(
            Position::new(s.start_xy_mm, s.clearance_z_mm),
            profile,
            offset,
        ),
        offset,
    );
    let emitted = verify_emitted_motions(plan.input, &endmill, &vbit, &original_options, start)?;
    timing.lap("emitted verification");
    report.status = emitted.status;
    report.emitted_motion_fingerprint = Some(hash(&(&endmill, &vbit))?);
    report.emitted_verification = Some(emitted);
    report.programs = evidence;
    Ok(ExportResult {
        programs: if report.status == VerificationStatus::Passed {
            programs
        } else {
            vec![]
        },
        report,
    })
}
