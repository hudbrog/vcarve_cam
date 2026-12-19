//! Retained compute transport shared by native and WebAssembly workers.
//!
//! A scene leaves the compute worker as a small metadata document
//! plus one binary payload (see `pages`). Motion geometry and stock cells are
//! never serialized into the metadata document.
#[cfg(not(target_arch = "wasm32"))]
mod native_preview;

use crate::pages::{
    Builder, Payload, SECTION_CONTOUR, SECTION_MOTIONS, SECTION_SIM, SECTION_STOCK,
};
use crate::sim::{Input, Motion, Resolution, Stock, ToolSpec};
use crate::stock_preview::{Preview, PreviewMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const PROTOCOL: &str = "cam-gui-retained-5";
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_WORKER_BYTES: usize = 128_000_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    /// Boxed so the request envelope stays small; the serialized frame is
    /// unchanged.
    Gui2(Box<crate::session::Command>),
    Busy,
}
#[repr(C)]
#[derive(
    Clone, Copy, Debug, PartialEq, Serialize, Deserialize, bytemuck::Pod, bytemuck::Zeroable,
)]
pub struct Vertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

/// Small, JSON-safe part of a scene result.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneMeta {
    pub protocol: String,
    pub name: String,
    pub report: Value,
    pub job: String,
    pub programs: Vec<cam_core::post::Program>,
    pub bounds: [f64; 4],
    pub contour_vertices: usize,
    pub rough_vertices: usize,
    pub motions: usize,
    pub page_motions: usize,
    pub motion_offset: usize,
    pub motion_len: usize,
    pub payload_bytes: usize,
    pub payload_sha256: String,
    pub sections: Vec<crate::pages::Section>,
    pub stock: Option<PreviewMeta>,
    pub sim: Option<SimMeta>,
    pub transport: TransportMeta,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimMeta {
    pub stock: Stock,
    pub tools: Vec<ToolSpec>,
    /// How each tool is held, in the same order as `tools`. A default entry
    /// means the tool states neither a shaft diameter nor a stickout.
    #[serde(default)]
    pub assemblies: Vec<cam_core::project::ToolAssembly>,
    /// What the machine holds the tool with. The display resolves the catalogue
    /// name into a body, so the segment numbers are not copied into every job.
    #[serde(default)]
    pub holder: Option<cam_core::post::HolderSelection>,
    pub resolution: Resolution,
    pub motions: usize,
    pub offset: usize,
    pub len: usize,
    /// The machine's stated rapid rate, when the applied machine configuration
    /// has one. The display times G0 moves with it and says so when it has to
    /// fall back to a stated assumption instead.
    #[serde(default)]
    pub rapid_rate_mm_min: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportMeta {
    pub metadata_bytes: usize,
    pub payload_bytes: usize,
    pub contour_bytes: usize,
    pub vertex_bytes: usize,
    pub stock_bytes: usize,
    pub sim_bytes: usize,
    pub motion_pages: usize,
    pub stock_checkpoints: usize,
}

/// Scene as the display process holds it: metadata plus the shared payload.
#[derive(Clone, Debug)]
pub struct Scene {
    pub meta: SceneMeta,
    pub payload: Arc<Vec<u8>>,
}

impl Scene {
    pub fn motion_count(&self) -> usize {
        self.meta.motions
    }
    /// Identity of the payload contents, derived from its hash. The renderer
    /// uses it to decide whether resident pages can still be trusted.
    pub fn identity(&self) -> u64 {
        u64::from_str_radix(self.meta.payload_sha256.get(..16).unwrap_or("0"), 16).unwrap_or(0)
    }
    pub fn vertex_count(&self) -> usize {
        self.meta.contour_vertices + self.meta.motions * 2
    }
    pub fn contour_bytes(&self) -> &[u8] {
        &self.payload[..self.meta.motion_offset]
    }
    pub fn motion_bytes(&self) -> &[u8] {
        &self.payload[self.meta.motion_offset..self.meta.motion_offset + self.meta.motion_len]
    }
    pub fn stock_cells(&self, checkpoint: usize) -> Option<&[u8]> {
        let section = self
            .meta
            .sections
            .iter()
            .filter(|s| s.kind == SECTION_STOCK)
            .nth(checkpoint)?;
        Some(&self.payload[section.offset..section.offset + section.len])
    }
    /// Rebuild the replayable display input when it was transported.
    pub fn sim_input(&self) -> Result<Option<Input>, String> {
        let Some(sim) = &self.meta.sim else {
            return Ok(None);
        };
        let motions = crate::sim::decode_motions(
            &self.payload[sim.offset..sim.offset + sim.len],
            sim.tools.len(),
        )?;
        if motions.len() != sim.motions {
            return Err("Transported motion stream length mismatch".into());
        }
        Ok(Some(Input {
            stock: sim.stock,
            tools: sim.tools.clone(),
            resolution: sim.resolution,
            motions,
            prefixes: Vec::new(),
        }))
    }
    pub fn stock_sections(&self) -> impl Iterator<Item = &crate::pages::Section> {
        self.meta
            .sections
            .iter()
            .filter(|s| s.kind == SECTION_STOCK)
    }
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn run(request: Request) -> Result<(SceneMeta, Vec<u8>), String> {
    match request {
        Request::Gui2(command) => crate::session::run(*command),
        Request::Busy => {
            // Deliberately non-yielding CPU work. Only the supervising process/Worker can stop it.
            let mut seed = 0x5eed_u64;
            loop {
                seed = std::hint::black_box(seed.wrapping_mul(6364136223846793005).wrapping_add(1));
            }
        }
    }
}

/// Run a request and keep the failure message next to the payload, so callers
/// can build the worker message without losing either half.
pub fn run_framed(request: Request) -> (Result<SceneMeta, String>, Vec<u8>) {
    match run(request) {
        Ok((meta, payload)) => (Ok(meta), payload),
        Err(error) => (Err(error), Vec::new()),
    }
}

/// Metadata document carried inside a worker message. The parent deserializes
/// exactly this shape (`{"Ok":…}` or `{"Err":…}`), so the two sides cannot drift
/// apart: both the native worker and the browser worker use this function.
pub fn metadata_document(result: &Result<SceneMeta, String>) -> Result<Vec<u8>, String> {
    serde_json::to_vec(result).map_err(|e| e.to_string())
}

/// Frame the metadata and payload. A large artwork-only native reply carries
/// the same frame losslessly compressed to fit the mailbox.
pub fn worker_message(request: Request) -> Result<Vec<u8>, String> {
    let (result, payload) = run_framed(request);
    let metadata = metadata_document(&result)?;
    #[cfg(not(target_arch = "wasm32"))]
    if result.as_ref().is_ok_and(|m| {
        (m.contour_vertices > 0 && m.motions == 0 && m.stock.is_none() && m.sim.is_none())
            || m.report["gui2"]["stageRoles"]
                .as_array()
                .is_some_and(|stages| {
                    !stages.is_empty() && stages.iter().all(|s| s["role"] == "plot")
                })
    }) && 4 + metadata.len() + payload.len() > MAX_WORKER_BYTES
    {
        drop(result);
        return match native_preview::encode(&metadata, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => Ok(crate::pages::frame_message(
                &metadata_document(&Err(error))?,
                &[],
            )),
        };
    }
    Ok(crate::pages::frame_message(&metadata, &payload))
}

/// Parent-side decoder for a worker message. This is the single place a worker
/// result becomes a scene, used by the native supervisor.
pub fn parse_worker_message(
    bytes: Vec<u8>,
) -> Result<(Result<SceneMeta, String>, Vec<u8>), String> {
    #[cfg(not(target_arch = "wasm32"))]
    let bytes = native_preview::decode(bytes)?;
    let (metadata, payload) = crate::pages::parse_message(bytes)?;
    let result: Result<SceneMeta, String> =
        serde_json::from_slice(&metadata).map_err(|e| e.to_string())?;
    Ok((result, payload))
}

pub(crate) struct Package {
    pub name: String,
    pub job: String,
    pub report: Value,
    pub programs: Vec<cam_core::post::Program>,
    pub bounds: [f64; 4],
    pub contour_vertices: usize,
    pub rough_vertices: usize,
    pub vertices: Vec<Vertex>,
    pub preview: Option<Preview>,
    pub sim: Option<SimPackage>,
}

pub(crate) struct SimPackage {
    pub stock: Stock,
    pub tools: Vec<ToolSpec>,
    pub assemblies: Vec<cam_core::project::ToolAssembly>,
    pub holder: Option<cam_core::post::HolderSelection>,
    pub resolution: Resolution,
    pub motions: Vec<Motion>,
    pub rapid_rate_mm_min: Option<f64>,
}

/// Assemble metadata plus the sectioned payload. `vertices` holds the contour
/// lines followed by two vertices per motion.
pub(crate) fn package(package: Package) -> Result<(SceneMeta, Vec<u8>), String> {
    let motions = (package.vertices.len() - package.contour_vertices) / 2;
    let mut builder = Builder::new();
    builder.push(
        SECTION_CONTOUR,
        bytemuck::cast_slice(&package.vertices[..package.contour_vertices]).to_vec(),
    );
    builder.push(
        SECTION_MOTIONS,
        bytemuck::cast_slice(&package.vertices[package.contour_vertices..]).to_vec(),
    );
    if let Some(preview) = &package.preview {
        for cells in &preview.cells {
            builder.push(SECTION_STOCK, cells.clone());
        }
    }
    if let Some(sim) = &package.sim {
        builder.push(SECTION_SIM, crate::sim::encode_motions(&sim.motions));
    }
    let parsed = Payload::parse(builder.finish())?;
    let sections = parsed.sections().to_vec();
    let (motion_offset, motion_len) = section_of(&parsed, SECTION_MOTIONS, 0)?;
    let stock_bytes = (0..package.preview.as_ref().map_or(0, |p| p.cells.len()))
        .filter_map(|i| parsed.find(SECTION_STOCK, i))
        .map(|s| s.len)
        .sum();
    let sim_bytes = parsed.find(SECTION_SIM, 0).map_or(0, |s| s.len);
    let (sim_offset, sim_len) = if sim_bytes > 0 {
        section_of(&parsed, SECTION_SIM, 0)?
    } else {
        (0, 0)
    };
    let payload = parsed.into_bytes();
    let transport = TransportMeta {
        metadata_bytes: 0,
        payload_bytes: payload.len(),
        contour_bytes: package.contour_vertices * std::mem::size_of::<Vertex>(),
        vertex_bytes: motions * 2 * std::mem::size_of::<Vertex>(),
        stock_bytes,
        sim_bytes,
        motion_pages: crate::pages::PageTable::new(motion_offset, motion_len, motions)?
            .page_count(),
        stock_checkpoints: package.preview.as_ref().map_or(0, |p| p.cells.len()),
    };
    let mut report = package.report;
    report["transport"] = serde_json::to_value(&transport).map_err(|e| e.to_string())?;
    let mut meta = SceneMeta {
        protocol: PROTOCOL.into(),
        name: package.name,
        report,
        job: package.job,
        programs: package.programs,
        bounds: package.bounds,
        contour_vertices: package.contour_vertices,
        rough_vertices: package.rough_vertices,
        motions,
        page_motions: crate::pages::PAGE_MOTIONS,
        motion_offset,
        motion_len,
        payload_bytes: payload.len(),
        payload_sha256: hash(&payload),
        sections,
        stock: package.preview.map(|p| p.meta),
        sim: package.sim.map(|s| SimMeta {
            stock: s.stock,
            tools: s.tools,
            assemblies: s.assemblies,
            holder: s.holder,
            resolution: s.resolution,
            motions: s.motions.len(),
            offset: sim_offset,
            len: sim_len,
            rapid_rate_mm_min: s.rapid_rate_mm_min,
        }),
        transport,
    };
    // Two passes so the reported metadata size includes the report itself.
    for _ in 0..2 {
        meta.transport.metadata_bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?.len();
    }
    Ok((meta, payload))
}

fn section_of(payload: &Payload, kind: u8, index: usize) -> Result<(usize, usize), String> {
    payload
        .find(kind, index)
        .map(|section| (section.offset, section.len))
        .ok_or_else(|| "Payload is missing a required section".into())
}

/// The compute process retains the full checkpoint ladder. Detailed grids
/// transport only the final frame on generation, just as preset changes and
/// seeks transport one frame, keeping the response below the worker limit.
pub(crate) fn final_stock_frame(meta: &mut SceneMeta, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let last_stock = meta
        .sections
        .iter()
        .rposition(|s| s.kind == SECTION_STOCK)
        .ok_or("Missing stock section")?;
    let mut builder = Builder::new();
    for (index, section) in meta.sections.iter().enumerate() {
        if section.kind != SECTION_STOCK || index == last_stock {
            builder.push(
                section.kind,
                bytes
                    .get(section.offset..section.offset + section.len)
                    .ok_or("Invalid scene section")?
                    .to_vec(),
            );
        }
    }
    let payload = Payload::parse(builder.finish())?;
    (meta.motion_offset, meta.motion_len) = section_of(&payload, SECTION_MOTIONS, 0)?;
    if let Some(sim) = &mut meta.sim {
        (sim.offset, sim.len) = section_of(&payload, SECTION_SIM, 0)?;
    }
    let stock = meta.stock.as_mut().ok_or("Missing stock metadata")?;
    let frame = stock.frames.pop().ok_or("Missing final stock frame")?;
    stock.frames = vec![frame];
    meta.transport.stock_bytes = payload.find(SECTION_STOCK, 0).unwrap().len;
    meta.transport.stock_checkpoints = 1;
    meta.sections = payload.sections().to_vec();
    let bytes = payload.into_bytes();
    meta.payload_bytes = bytes.len();
    meta.payload_sha256 = hash(&bytes);
    meta.transport.payload_bytes = bytes.len();
    meta.report["transport"] = serde_json::to_value(&meta.transport).map_err(|e| e.to_string())?;
    for _ in 0..2 {
        meta.transport.metadata_bytes = serde_json::to_vec(meta).map_err(|e| e.to_string())?.len();
    }
    Ok(bytes)
}

/// Normalized scene coordinates of one plan point. This is **the** conversion
/// from plan millimetres into the space the viewport draws in: the motion
/// vertices, the contour outline and the picker index all rest on it, so the
/// cutter marker has to as well. A point that skips it keeps its millimetres
/// and lands a scene-extent or two away from the path it belongs to — a marker
/// off in the distance with a trail running out of the viewport.
pub(crate) fn scene_point(p: [f64; 3], b: [f64; 4]) -> [f32; 3] {
    let size = (b[2] - b[0]).max(b[3] - b[1]).max(0.001);
    [
        ((p[0] - (b[0] + b[2]) / 2.) / size * 1.6) as f32,
        ((p[1] - (b[1] + b[3]) / 2.) / size * 1.6) as f32,
        (p[2] / size * 1.6) as f32,
    ]
}

pub(crate) fn vertex(p: [f64; 3], b: [f64; 4], color: [f32; 4]) -> Vertex {
    Vertex {
        position: scene_point(p, b),
        color,
    }
}
