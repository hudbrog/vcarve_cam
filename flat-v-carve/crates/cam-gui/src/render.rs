//! Paged wgpu scene batches plus translucent overlay geometry.
//!
//! Motion geometry is uploaded page by page. A page whose fingerprint matches
//! the resident page is never copied again, so an idle frame, a camera change
//! or a reload of the identical scene performs no transfer at all. Pages the
//! display no longer needs are evicted once the resident budget is exceeded;
//! they are re-uploaded from the retained CPU payload rather than re-planned.
use crate::compute::Vertex;
use crate::pages::PageTable;
use crate::paging::Pager;
use eframe::egui_wgpu::{self, wgpu};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

pub const VERTEX_BYTES: usize = std::mem::size_of::<Vertex>();
pub const DEFAULT_PAGE_BUDGET: u64 = 64 * 1024 * 1024;
/// Retained display-data budget for the browser target (plan section 2.5):
/// motion pages, CPU scene caches and stock checkpoints. It is the number the
/// diagnostics compare their declared categories against; categories a page
/// cannot measure are disclosed as unknown instead of being counted as zero.
pub const BROWSER_DISPLAY_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
/// Motion bytes one frame may copy. A cold scene load continues on the next
/// frames instead of copying the whole resident budget in a single `prepare`,
/// and the display asks for another frame while anything is still deferred.
pub const PAGE_UPLOAD_BUDGET_PER_FRAME: u64 = 4 * crate::pages::PAGE_BYTES as u64;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub upload_bytes: u64,
    pub uploads: u64,
    pub uploads_skipped: u64,
    pub page_uploads: u64,
    pub overlay_bytes: u64,
    pub resident_pages: usize,
    pub resident_bytes: u64,
    /// Pages the display asked for but the resident budget did not admit.
    pub budget_omitted: usize,
    pub admitted_pages: usize,
    pub evictions: u64,
    pub recoveries: u64,
    pub injected_errors: u64,
    pub last_error: Option<String>,
    pub scene_buffer_bytes: u64,
    /// Needed pages the last frame's copy budget pushed to a later frame.
    pub pages_deferred: usize,
    /// Frames that ended with pages still deferred, i.e. how long a cold load
    /// took. Zero on an idle scene.
    pub frames_loading: u64,
}

pub type SharedStats = Arc<Mutex<Stats>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drill {
    #[default]
    None,
    /// Destroy and rebuild every persistent GPU resource from retained CPU data.
    Recover,
    /// Submit a real invalid wgpu operation and capture the reported error.
    InjectError,
}

/// Page-aligned byte base for the motion section inside the GPU buffer.
pub fn page_base_bytes(contour_vertices: usize) -> usize {
    (contour_vertices * VERTEX_BYTES).div_ceil(VERTEX_BYTES) * VERTEX_BYTES
}

pub struct Resources {
    line_pipeline: wgpu::RenderPipeline,
    triangle_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    bind: wgpu::BindGroup,
    camera: wgpu::Buffer,
    scene: wgpu::Buffer,
    motion: wgpu::Buffer,
    overlay_lines: wgpu::Buffer,
    overlay_triangles: wgpu::Buffer,
    scene_capacity: u64,
    motion_capacity: u64,
    scene_fits: bool,
    lines_capacity: u64,
    triangles_capacity: u64,
    format: wgpu::TextureFormat,
    pager: Pager,
    overlay_revision: u64,
    contour_identity: Option<(u64, usize, usize)>,
    pub stats: SharedStats,
}

impl Resources {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, stats: SharedStats) -> Self {
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("CAM GUI camera"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (line_pipeline, triangle_pipeline, layout, bind) = build_gpu(device, format, &camera);
        let resources = Self {
            line_pipeline,
            triangle_pipeline,
            layout,
            bind,
            camera,
            scene: buffer(device, 4, wgpu::BufferUsages::VERTEX),
            motion: buffer(device, 4, wgpu::BufferUsages::VERTEX),
            overlay_lines: buffer(device, 4, wgpu::BufferUsages::VERTEX),
            overlay_triangles: buffer(device, 4, wgpu::BufferUsages::VERTEX),
            scene_capacity: 4,
            motion_capacity: 4,
            scene_fits: true,
            lines_capacity: 4,
            triangles_capacity: 4,
            format,
            pager: Pager::new(DEFAULT_PAGE_BUDGET),
            overlay_revision: u64::MAX,
            contour_identity: None,
            stats,
        };
        resources.stats.lock().unwrap().scene_buffer_bytes =
            resources.scene_capacity + resources.motion_capacity;
        resources
    }

    /// Rebuild pipelines, bind group and buffers. Recovery uses this path, so
    /// every page is re-copied from the retained CPU payload on the next frame.
    fn recreate(&mut self, device: &wgpu::Device) {
        let (line_pipeline, triangle_pipeline, layout, bind) =
            build_gpu(device, self.format, &self.camera);
        self.line_pipeline = line_pipeline;
        self.triangle_pipeline = triangle_pipeline;
        self.layout = layout;
        self.bind = bind;
        self.scene = buffer(device, self.scene_capacity, wgpu::BufferUsages::VERTEX);
        self.motion = buffer(device, self.motion_capacity, wgpu::BufferUsages::VERTEX);
        self.overlay_lines = buffer(device, self.lines_capacity, wgpu::BufferUsages::VERTEX);
        self.overlay_triangles =
            buffer(device, self.triangles_capacity, wgpu::BufferUsages::VERTEX);
        self.overlay_revision = u64::MAX;
        self.contour_identity = None;
        self.pager.forget();
        let mut stats = self.stats.lock().unwrap();
        stats.recoveries += 1;
        stats.resident_pages = 0;
        stats.resident_bytes = 0;
        stats.last_error = None;
        stats.scene_buffer_bytes = self.scene_capacity + self.motion_capacity;
    }

    fn ensure_scene(&mut self, device: &wgpu::Device, artwork: u64, motions: u64) -> bool {
        let limit = device.limits().max_buffer_size;
        if artwork.max(motions) > limit {
            self.scene_fits = false;
            self.stats.lock().unwrap().last_error = Some(format!(
                "Scene exceeds the GPU's {} MiB vertex buffer limit",
                limit >> 20
            ));
            return false;
        }
        if !self.scene_fits {
            self.stats.lock().unwrap().last_error = None;
            self.scene_fits = true;
        }
        if artwork > self.scene_capacity {
            self.scene_capacity = artwork;
            self.scene = buffer(device, artwork, wgpu::BufferUsages::VERTEX);
            self.contour_identity = None;
        }
        if motions > self.motion_capacity {
            self.motion_capacity = motions;
            self.motion = buffer(device, motions, wgpu::BufferUsages::VERTEX);
            self.pager.forget();
        }
        self.stats.lock().unwrap().scene_buffer_bytes = self.scene_capacity + self.motion_capacity;
        true
    }
}

fn build_gpu(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    camera: &wgpu::Buffer,
) -> (
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::BindGroupLayout,
    wgpu::BindGroup,
) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("CAM GUI scene"),
        source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("CAM GUI scene layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("CAM GUI scene bind"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera.as_entire_binding(),
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[&layout],
        push_constant_ranges: &[],
    });
    let pipeline = |topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("CAM GUI scene"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: VERTEX_BYTES as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        })
    };
    (
        pipeline(wgpu::PrimitiveTopology::LineList),
        pipeline(wgpu::PrimitiveTopology::TriangleList),
        layout,
        bind,
    )
}

fn buffer(device: &wgpu::Device, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("CAM GUI retained batch"),
        size: size.max(4),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub struct Callback {
    /// Whole scene payload; pages are copied straight out of it.
    pub payload: Arc<Vec<u8>>,
    /// Identity of the payload contents; a new identity re-uploads pages.
    pub identity: u64,
    pub table: PageTable,
    /// Fingerprint per page, computed once by the display process.
    pub hashes: Arc<Vec<Option<u64>>>,
    /// Pages the current display needs, nearest the playhead first.
    pub required: Vec<usize>,
    /// Exact stage and playback span, independent of resident page boundaries.
    pub visible: std::ops::Range<usize>,
    pub budget_bytes: u64,
    pub contour_vertices: usize,
    pub contour_draw_ranges: Vec<std::ops::Range<u32>>,
    pub contour_range: std::ops::Range<usize>,
    pub revision: u64,
    /// The `camera::Camera::uniform` value `scene.wgsl` reads.
    pub camera: [f32; 8],
    pub lines: Arc<Vec<Vertex>>,
    pub triangles: Arc<Vec<Vertex>>,
    pub drill: Drill,
}

impl egui_wgpu::CallbackTrait for Callback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _: &egui_wgpu::ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(r) = resources.get_mut::<Resources>() else {
            return Vec::new();
        };
        if self.drill == Drill::Recover {
            r.recreate(device);
        }
        if r.pager.budget() != self.budget_bytes {
            r.pager.set_budget(self.budget_bytes);
            r.overlay_revision = u64::MAX;
        }
        if r.pager.frame_budget() != PAGE_UPLOAD_BUDGET_PER_FRAME {
            r.pager.set_frame_budget(PAGE_UPLOAD_BUDGET_PER_FRAME);
        }
        let base_bytes = page_base_bytes(self.contour_vertices);
        if !r.ensure_scene(device, base_bytes as u64, self.table.buffer_bytes() as u64) {
            return Vec::new();
        }
        let contour_identity = (
            self.identity,
            self.contour_range.start,
            self.contour_range.end,
        );
        if base_bytes > 0
            && self.contour_range.len() == base_bytes
            && r.contour_identity != Some(contour_identity)
        {
            queue.write_buffer(&r.scene, 0, &self.payload[self.contour_range.clone()]);
            r.contour_identity = Some(contour_identity);
        }
        queue.write_buffer(&r.camera, 0, bytemuck::cast_slice(&self.camera));
        let table = self.table;
        let plan = r.pager.plan(
            self.identity,
            &table,
            &self.hashes,
            &self.required,
            |page| table.bytes_of(page),
        );
        for upload in &plan.uploads {
            let offset = upload.slot_offset as u64;
            queue.write_buffer(
                &r.motion,
                offset,
                &self.payload[upload.offset..upload.offset + upload.len],
            );
        }
        // Overlay geometry is small and changes with the selection or playhead.
        if r.overlay_revision != self.revision {
            let line_bytes = bytemuck::cast_slice(&self.lines);
            let triangle_bytes = bytemuck::cast_slice(&self.triangles);
            if line_bytes.len() as u64 > r.lines_capacity {
                r.lines_capacity = (line_bytes.len() as u64).next_power_of_two();
                r.overlay_lines = buffer(device, r.lines_capacity, wgpu::BufferUsages::VERTEX);
            }
            if triangle_bytes.len() as u64 > r.triangles_capacity {
                r.triangles_capacity = (triangle_bytes.len() as u64).next_power_of_two();
                r.overlay_triangles =
                    buffer(device, r.triangles_capacity, wgpu::BufferUsages::VERTEX);
            }
            if !line_bytes.is_empty() {
                queue.write_buffer(&r.overlay_lines, 0, line_bytes);
            }
            if !triangle_bytes.is_empty() {
                queue.write_buffer(&r.overlay_triangles, 0, triangle_bytes);
            }
            r.overlay_revision = self.revision;
            r.stats.lock().unwrap().overlay_bytes +=
                (line_bytes.len() + triangle_bytes.len()) as u64;
        }
        {
            let mut stats = r.stats.lock().unwrap();
            stats.uploads += plan.uploads.len() as u64;
            stats.page_uploads += plan.uploads.len() as u64;
            stats.uploads_skipped += plan.skipped as u64;
            stats.upload_bytes += plan.upload_bytes();
            stats.evictions += plan.evicted as u64;
            stats.budget_omitted = plan.omitted;
            stats.pages_deferred = plan.deferred;
            if plan.deferred > 0 {
                stats.frames_loading += 1;
            }
            stats.admitted_pages = plan.admitted;
            stats.resident_pages = plan.resident_pages;
            stats.resident_bytes = plan.resident_bytes;
        }
        if self.drill == Drill::InjectError {
            inject_validation_error(device, r);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(r) = resources.get::<Resources>() else {
            return;
        };
        if !r.scene_fits {
            return;
        }
        let page_vertices = (self.table.page_motions * 2) as u32;
        if self.contour_vertices > 0 {
            pass.set_pipeline(&r.line_pipeline);
            pass.set_bind_group(0, &r.bind, &[]);
            pass.set_vertex_buffer(0, r.scene.slice(..));
            for range in &self.contour_draw_ranges {
                pass.draw(range.clone(), 0..1);
            }
        }
        pass.set_pipeline(&r.line_pipeline);
        pass.set_bind_group(0, &r.bind, &[]);
        pass.set_vertex_buffer(0, r.motion.slice(..));
        for page in &self.required {
            if !r.pager.is_resident(*page) {
                continue;
            }
            let motions = self.table.motions_in(*page);
            let clipped = clip_motion_page(motions.clone(), self.visible.clone());
            let count = (clipped.len() * 2) as u32;
            if count == 0 {
                continue;
            }
            let start = *page as u32 * page_vertices + ((clipped.start - motions.start) * 2) as u32;
            pass.draw(start..start + count, 0..1);
        }
        if !self.triangles.is_empty() {
            pass.set_pipeline(&r.triangle_pipeline);
            pass.set_vertex_buffer(0, r.overlay_triangles.slice(..));
            pass.draw(0..self.triangles.len() as u32, 0..1);
        }
        if !self.lines.is_empty() {
            pass.set_pipeline(&r.line_pipeline);
            pass.set_vertex_buffer(0, r.overlay_lines.slice(..));
            pass.draw(0..self.lines.len() as u32, 0..1);
        }
    }
}

/// Highlight resident artwork after the stock pass, without tessellating a
/// second copy of the selected paths into egui's shared frame buffers.
pub struct ChainHighlight(pub Vec<std::ops::Range<u32>>);

/// Adjacent visible spans share a draw call. Keep gaps for hidden items and
/// unselected chains even when the artwork on both sides is visible.
pub fn draw_ranges(
    spans: impl IntoIterator<Item = std::ops::Range<u32>>,
) -> Vec<std::ops::Range<u32>> {
    let mut ranges: Vec<std::ops::Range<u32>> = Vec::new();
    for range in spans {
        if range.is_empty() {
            continue;
        }
        if let Some(last) = ranges.last_mut()
            && last.end == range.start
        {
            last.end = range.end;
        } else {
            ranges.push(range);
        }
    }
    ranges
}

impl egui_wgpu::CallbackTrait for ChainHighlight {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(r) = resources.get::<Resources>() else {
            return;
        };
        if !r.scene_fits {
            return;
        }
        pass.set_pipeline(&r.line_pipeline);
        pass.set_bind_group(0, &r.bind, &[]);
        pass.set_vertex_buffer(0, r.scene.slice(..));
        for range in &self.0 {
            pass.draw(range.clone(), 1..2);
        }
    }
}

/// Submit a real invalid operation and read the reported error. The device
/// stays usable: only the invalid request is dropped.
fn inject_validation_error(device: &wgpu::Device, resources: &mut Resources) {
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let invalid = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("CAM GUI invalid size probe"),
        size: 3,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    drop(invalid);
    let message = drain_error_scope(device);
    let mut stats = resources.stats.lock().unwrap();
    stats.injected_errors += 1;
    stats.last_error =
        Some(message.unwrap_or_else(|| "error scope did not resolve on this backend".into()));
}

fn drain_error_scope(device: &wgpu::Device) -> Option<String> {
    let mut scope = std::pin::pin!(device.pop_error_scope());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    for _ in 0..256 {
        if let std::task::Poll::Ready(error) = scope.as_mut().poll(&mut context) {
            return error.map(|error| error.to_string());
        }
        if device.poll(wgpu::PollType::Poll).is_err() {
            break;
        }
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::yield_now();
    }
    None
}

/// Empty intersections stay anchored inside the page, avoiding underflow.
pub fn clip_motion_page(
    page: std::ops::Range<usize>,
    visible: std::ops::Range<usize>,
) -> std::ops::Range<usize> {
    let start = visible.start.clamp(page.start, page.end);
    start..visible.end.clamp(start, page.end)
}

#[cfg(test)]
mod span_tests {
    use super::*;
    #[test]
    fn draw_ranges_merge_adjacent_visible_artwork_without_drawing_hidden_spans() {
        assert_eq!(
            draw_ranges([0..4, 4..4, 4..10, 14..18, 18..22]),
            [0..10, 14..22]
        );
    }
    #[test]
    fn stage_and_playhead_clip_inside_resident_pages() {
        assert_eq!(clip_motion_page(0..8192, 4000..6000), 4000..6000);
        assert_eq!(clip_motion_page(8192..16384, 4000..9000), 8192..9000);
        assert_eq!(clip_motion_page(0..8192, 8192..9000), 8192..8192);
        assert_eq!(clip_motion_page(8192..16384, 0..100), 8192..8192);
        assert_eq!(clip_motion_page(0..8192, 0..0), 0..0);
    }
}
