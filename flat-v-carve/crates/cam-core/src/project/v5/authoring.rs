//! Starting a project from one SVG.
//!
//! The GUI and the command line share this constructor so a file imported
//! either way is the same document: one artwork item, its page-sized stock and
//! the planning tolerances. The operation list and the job tools stay empty —
//! an import is artwork, not a machining step — so Face, Flat V-carve, Profile
//! and drag knife are only ever added by an explicit user action.
use super::{ArtworkContent, ArtworkItem, ArtworkItemId, CamJobV5, SvgInterpretation, artwork};
use crate::{
    geometry::{Point, Result},
    job::{PlanningTolerances, SourceSnapshot},
    project::{SetupSettings, StockSetup, error},
};

/// The whole SVG page, including its placement, as a stock rectangle. Page
/// capture is a page measurement, not the bounds of the drawn paths.
pub fn page_stock(item: &ArtworkItem) -> Result<crate::project::RectXY> {
    let (origin, width, height) = match &item.content {
        ArtworkContent::Svg(source) => {
            let g = crate::svg::import_svg(&source.svg, &item.import_options(), None)?;
            (Point::new(0., 0.), g.page_width_mm, g.page_height_mm)
        }
        ArtworkContent::Sketch(sketch) => {
            sketch.validate_structure()?;
            (
                sketch.frame.min,
                sketch.frame.width_mm,
                sketch.frame.height_mm,
            )
        }
    };
    placed_page_stock(item, origin, width, height)
}

fn placed_page_stock(
    item: &ArtworkItem,
    origin: Point,
    width: f64,
    height: f64,
) -> Result<crate::project::RectXY> {
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for (x, y) in [(0., 0.), (width, 0.), (0., height), (width, height)] {
        let p = item
            .placement
            .to_setup(Point::new(origin.x + x, origin.y + y))?;
        min[0] = min[0].min(p.x);
        min[1] = min[1].min(p.y);
        max[0] = max[0].max(p.x);
        max[1] = max[1].max(p.y);
    }
    Ok(crate::project::RectXY {
        min_x_mm: min[0],
        min_y_mm: min[1],
        width_mm: max[0] - min[0],
        length_mm: max[1] - min[1],
    })
}

/// A new schema-5 document holding exactly this artwork.
pub fn from_svg(filename: String, svg: String, geometry_tolerance_mm: f64) -> Result<CamJobV5> {
    Ok(import_document(filename, svg, geometry_tolerance_mm)?.0)
}

/// Import the same document together with the catalogue used by the workspace.
pub fn from_svg_with_catalogue(
    filename: String,
    svg: String,
    geometry_tolerance_mm: f64,
) -> Result<(CamJobV5, artwork::ItemCatalogue)> {
    let (job, catalogue) = import_document(filename, svg, geometry_tolerance_mm)?;
    let item = artwork::qualify_catalogue(&job.artwork[0], Ok(catalogue))?;
    Ok((job, item))
}

fn import_document(
    filename: String,
    svg: String,
    geometry_tolerance_mm: f64,
) -> Result<(CamJobV5, crate::contours::ContourCatalogue)> {
    if !geometry_tolerance_mm.is_finite() || geometry_tolerance_mm <= 0. {
        return Err(error(
            "PROJECT_PARAMETER",
            "geometry_tolerance_mm must be finite and positive",
        ));
    }
    let item = ArtworkItem {
        id: ArtworkItemId("artwork-1".into()),
        name: filename.clone(),
        content: ArtworkContent::Svg(SourceSnapshot {
            filename: filename.clone(),
            svg,
        }),
        import_settings: SvgInterpretation {
            geometry_tolerance_mm,
            ticks_per_mm: None,
        },
        placement: Default::default(),
    };
    // Import admission belongs to the one SVG importer: units, geometry
    // interpretation and unsupported content are resolved there, so a source
    // without usable geometry is refused by the importer rather than by a gate
    // shaped around one operation kind.
    let imported =
        artwork::materialize_item(&item, None).map_err(|e| error("SVG_IMPORT", e.message))?;
    let stock = placed_page_stock(
        &item,
        Point::new(0., 0.),
        imported.geometry.page_width_mm,
        imported.geometry.page_height_mm,
    )?;
    let job = CamJobV5 {
        schema_version: 5,
        name: filename,
        setup: SetupSettings {
            stock: StockSetup {
                thickness_mm: Some(18.),
                xy: Some(stock),
            },
            clearance_above_stock_mm: Some(5.),
            start_xy_mm: Some(Point::new(0., 0.)),
            ..Default::default()
        },
        artwork: vec![item],
        tools: vec![],
        operations: vec![],
        tolerances: PlanningTolerances {
            motion_tolerance_mm: Some(0.01),
            verification_tolerance_mm: Some(0.05),
            // A new job fits milling arcs within a tenth of what it verifies;
            // the operator can clear or retune it on the tolerances tab.
            arc_fit_tolerance_mm: Some(0.005),
        },
        machine_configuration: None,
    };
    job.validate_structure()?;
    Ok((job, imported.catalogue))
}
