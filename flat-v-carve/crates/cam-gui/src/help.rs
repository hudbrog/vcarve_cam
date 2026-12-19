//! Context help is shared by inspector and library controls. Hover for a quick
//! explanation; click to keep it open while reading.
use super::*;

pub(crate) fn icon(ui: &mut egui::Ui, label: &str) {
    let Some(body) = explanation(label) else {
        return;
    };
    ui.push_id(("setting-help", label), |ui| {
        ui.spacing_mut().button_padding = egui::vec2(2., 1.);
        let r = ui.add(
            egui::Button::new("?")
                .corner_radius(20)
                .min_size(egui::vec2(18., 18.))
                .small(),
        );
        observe_control(&format!("Help {label}"), r.rect);
        let r = r.on_hover_text(body);
        egui::Popup::from_toggle_button_response(&r).show(|ui| {
            ui.set_max_width(340.);
            ui.strong(label);
            ui.label(body);
            if label.contains("M6")
                || label.contains("Contract")
                || label.contains("compensation")
                || label.contains("tolerance")
                || label.contains("offset")
                || label.contains("Tool number")
            {
                ui.hyperlink_to(
                    "LinuxCNC command reference",
                    "https://linuxcnc.org/docs/stable/html/gcode/g-code.html",
                );
            }
        });
    });
}
pub(crate) fn label(ui: &mut egui::Ui, name: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(name);
        icon(ui, name);
    });
}

pub(super) fn explanation(label: &str) -> Option<&'static str> {
    if let Some(field) = FIELDS.iter().position(|s| *s == label) {
        return Some(FIELD_HELP[field]);
    }
    let label = if label == "Job compensation" {
        "Job length compensation"
    } else {
        label
    };
    let name = label
        .strip_prefix("Library ")
        .or_else(|| label.strip_prefix("Copied "))
        .unwrap_or(label);
    Some(match name {
        "tool name" => {
            "Your name for this physical cutter. Different tools may have the same diameter; changing the name does not merge them."
        }
        "diameter" => FIELD_HELP[12],
        "cutting length" => FIELD_HELP[13],
        "V-bit angle" => FIELD_HELP[16],
        "tip diameter" => FIELD_HELP[17],
        "cutting diameter" => FIELD_HELP[18],
        "cutting height" => FIELD_HELP[19],
        "tip angle" => {
            "Included angle of the drill's conical point, in degrees; 118° is the common general-purpose default. A full-diameter hole bottom over-drills the tip by the cone height this angle and the diameter imply."
        }
        "plunge" | "Endmill can plunge" | "V-bit can plunge" => {
            "Can this cutter feed straight down into material? Choose Yes only for a cutter designed for it (for example a center-cutting endmill). This capability is copied with library geometry; the operation still chooses plunge or ramp entry."
        }
        "Drill bit can plunge" => {
            "Whether the drill bit can feed straight down into material. This capability is copied from the tool library; ordinary drill bits support plunging."
        }
        "Drawing feed" => "Speed of the pen along a selected line, in mm/min.",
        "Lowering feed" => {
            "Speed of the vertical approach from clearance to the drawing surface, in mm/min."
        }
        "Drilling feed" => {
            "Speed at which the drill bit feeds down the hole, in mm/min. Use the drilling feed recommended for the bit, stock material and spindle speed."
        }
        "ramp" | "Endmill can ramp" => {
            "Can this tool cut while moving sideways and down together? This is a cutter capability. Ramp angle and ramp feed are separate operation settings."
        }
        "rotation" | "Endmill direction" | "V-bit direction" => {
            "Spindle rotation: CW emits M3, CCW emits M4. For a conventional right-hand cutter use CW, viewed from the spindle toward the work. This is spindle rotation, not climb/conventional path direction. Library rotation is copied when applying the tool; the job can override it."
        }
        "blade offset" => {
            "Distance in millimeters between the passive knife's pivot axis and cutting tip. Use the blade manufacturer's geometry."
        }
        "cut depth" => "Maximum supported depth of this knife blade, in millimeters.",
        "Profile name" => {
            "A descriptive name for this set of cutting values, such as Plywood roughing. Applying it copies the values into one job assignment."
        }
        "Profile material" => {
            "Optional material note to help choose the profile. It does not alter feeds automatically."
        }
        "Profile machine context" => {
            "Optional note about the machine for which these cutting values were chosen. It does not apply a machine configuration."
        }
        "Profile spindle RPM" => FIELD_HELP[11],
        "Profile cutting feed" => FIELD_HELP[2],
        "Profile plunge feed" => FIELD_HELP[10],
        "Profile stepdown" => FIELD_HELP[8],
        "Profile stepover" => FIELD_HELP[9],
        "Profile swivel feed" => FIELD_HELP[65],
        "New machine ID" => {
            "A short unique name for your machine configuration, for example workshop-router. This is a library identifier, not a controller address."
        }
        "Work offset" | "Job work offset" => {
            "Select the controller work coordinate system (G54, G55, etc.) whose zero you set for this stock. The CAM work zero is the corresponding point on the job. Choose the same work offset on the machine."
        }
        "Tool changes" => {
            "Separate files allow a fresh Z touch-off for each tool. FluidNC M6 saves one .nc file. Home first and fit T1. Configure m6_macro on the spindle to raise Z and park XY in machine coordinates. The file supplies M0. Resume only with the next tool at the same effective length."
        }
        "Configuration clearance" => FIELD_HELP[7],
        "Configuration precision" => FIELD_HELP[35],
        "Configuration spinup seconds" => FIELD_HELP[34],
        "Length compensation" | "Job length compensation" => {
            "Tool table: output uses G43 Hn to apply the measured tool length in controller table entry Hn. Macro managed: your M6/tool-change procedure applies the measured Z compensation itself; this program emits no G43 H and H fields are unnecessary. Choose the method your controller actually uses."
        }
        "Coolant" | "Job coolant" => {
            "Off, flood (M8), or mist (M7), as supported by your machine. This configures coolant output; it does not affect simulated stock removal."
        }
        "Path control" | "Job path control" => {
            "Exact path (G61) follows programmed points, slowing as needed. Blend (G64) permits smoothing within the chosen tolerance and can run short segments more smoothly. This affects controller motion, not the CAM geometry."
        }
        "Configuration blend tolerance" => FIELD_HELP[36],
        "Configuration naive CAM tolerance" => {
            "LinuxCNC G64 Q, in millimeters: merge nearly collinear short feed moves into longer moves. Larger values can run smoother but discard more small detail. Example: 0.01 mm. Zero disables this simplification; when Q is omitted, LinuxCNC uses P. Active only in Blend mode. This is controller smoothing, separate from CAM planning tolerance."
        }
        "Explicit program start position" => {
            "Optional machine-contract position before this program's first move, in the selected work coordinates. Set it only if your setup procedure guarantees that position. It is different from Stock setup Start XY, which controls planning order."
        }
        "Program start X" | "Program start Y" | "Program start Z" => {
            "The guaranteed tool-tip position before the program begins, in the selected work coordinate system and millimeters. This must describe the real setup position, including Z; it is not the planner's preferred start point."
        }
        "M6 contract" => {
            "M6 is the controller's tool-change command. CAM cannot inspect your machine's M6 macro, tool setter or manual change procedure. Describe what it guarantees so checked output can safely join motions before and after a change. A manual tool change still needs a known return position and correct tool length compensation."
        }
        "Contract reference" => {
            "A note identifying how you checked your tool-change behavior: a manual section, macro filename/revision, or a description of your verified procedure. Example: 'toolchange.ngc revision 3: probe tool, restore work datum, return at clearance'. It is not executable code, a password, or a special reference number."
        }
        "Contract reviewed" => {
            "Confirm that you checked the notes and return behavior against your real controller or tool-change procedure. Completing this checkbox alone does not establish the other guarantees."
        }
        "Preserves work datum" => {
            "After M6, the same work offset/stock zero still applies, with no work-frame rotation. The new tool tip must refer to the same stock coordinates after length compensation."
        }
        "Local offsets unused" => {
            "The tool-change procedure leaves G52/G92 local coordinate shifts unused. This exporter cannot account for a hidden local shift left active by the macro."
        }
        "Z-only tool offsets" => {
            "Tool-length compensation changes Z only. This output workflow does not model lateral (X/Y) tool offsets or a rotated coordinate frame."
        }
        "M6 return" => {
            "Caller: the new tool tip returns to the position where M6 was called, after compensation. Fixed: it ends at the specified work-coordinate XYZ. Safe retract: your procedure guarantees an unobstructed upward retract and XY transit at the specified Z. Pick the behavior you have actually checked; none is universal."
        }
        "M6 fixed X" | "M6 fixed Y" | "M6 fixed Z" => {
            "The new tool tip's guaranteed position after M6 and length compensation, in millimeters in the selected work coordinates. Values must match the machine procedure."
        }
        "M6 retract Z" => {
            "The work-coordinate Z height at which your machine procedure guarantees clear XY travel after changing the tool. This is an absolute work Z, not the generic clearance distance above stock."
        }
        "M6 transit X" | "M6 transit Y" => {
            "The XY position used by the machine-owned safe-retract transition, in work coordinates. Enter values guaranteed by your M6 procedure."
        }
        "Operation top" => {
            "The height from which this operation measures its depth. Stock top is the common carving reference; the signed top offset adjusts it."
        }
        "Endmill entry" => {
            "Plunge feeds straight down and requires a plunge-capable cutter. Ramp feeds sideways while descending and requires a ramp-capable cutter, with a ramp angle and feed. Select the entry strategy supported by your tool and available space."
        }
        "Work zero" => {
            "The point you will set as zero on the machine for this stock. It shifts output coordinates; simulated geometry remains in setup coordinates."
        }
        "Z datum" => {
            "Which surface of the stock you will set as Z0 on the machine. Stock top is the surface the tool touches first; stock bottom is the underside resting on the table or mat. Every Z in the generated program is measured from the surface you pick here, and the simulated stock stays in setup coordinates either way. CAM cannot see how your machine measures tools: if your M6 touch-off always references the table, zero on that same surface too, or make sure tool-length compensation reproduces it. Choosing the wrong surface is what cuts through the spoilboard or cutting mat, so confirm this before generating."
        }
        "From library" => {
            "Select a saved cutter and optionally a cutting profile, then Apply. This copies geometry, capabilities and specified spindle direction, plus selected cutting values, into this job. Later library edits do not silently change the job."
        }
        "Assigned job tool" => {
            "The physical tool copy used by this assignment. Reusing a job tool shares geometry; cutting values remain specific to each assignment."
        }
        "Carving mode" => {
            "Endmill only clears as much of the V-shaped target as the endmill can reach. Combined also runs the V-bit finishing stage for the remaining detail. Both modes need V-bit geometry to define the target shape; only Combined needs V-bit cutting values and a controller tool number."
        }
        "Clearing strategy" => {
            "Depth-dependent clearing computes the reachable region separately at each depth. Deepest-region clearing uses the region reachable at the deepest cut for all layers. These can produce different coverage on sloped V-shaped targets."
        }
        "Between cuts" => {
            "What the V-bit does between two cutting excursions. Retract to clearance is the released behaviour: every excursion ends at the clearance plane above the stock top. Lift clear of the cut retracts only to the same clearance measured from the pass depth, which keeps the cycle but shortens the up-and-down travel. Route through the cut keeps the bit down wherever the shape itself allows the travel: it joins straight where the V-bit's cone at pass depth still fits inside the target — there the cut is one this stage already owes, so the join changes only the order of removal — and where it does not, a corner or a chord that would leave the shape, it travels around through the middle instead. Either way the join is taken only while it is quicker than the lift it replaces, and a route's every metre is checked by the same continuous sweep bound that checks every cut, so it can never leave the shape. Joining at depth leaves no clearance for a tool-length measurement error, which shows up as a mark along the join; on a fragile cutter the detours also engage the cone sideways at full depth. Retract to clearance avoids both."
        }
        "View controls" => {
            "Drag with the left button to orbit the view; drag with the middle button, or hold Shift and drag, to pan. The wheel (or a pinch and ctrl-wheel gesture) zooms toward the pointer. Top and Isometric set two familiar views; Front, Back, Left and Right are true elevations, and in those the stock is drawn as a section and a click moves the section along the axis you are facing. View sets the elevation numerically, Fit re-frames the scene without changing the elevation. The camera is display only: it never changes the job, the machining or the exported program."
        }
        "Stock resize anchor" => {
            "Which point of the stock rectangle stays put when you change its width or length. Min corner is what this editor has always done: the lower-left corner keeps its setup coordinates. Stock centre keeps the rectangle's own centre. Artwork bounds keeps the placed artwork centred in the stock. No anchor ever moves the artwork: only the stock rectangle moves, and geometry that ends up outside it is reported with the item names."
        }
        _ if label.starts_with("Configuration T ") => FIELD_HELP[32],
        _ if label.starts_with("Configuration H ") => FIELD_HELP[33],
        _ => return None,
    })
}

const FIELD_HELP: [&str; FIELDS.len()] = [
    "Total carving depth below the operation top, in millimeters. Stepdown controls how much is removed in each pass.",
    "Material left on walls by roughing, in millimeters, for a later finishing pass. Zero requests no extra allowance.",
    "Endmill cutting speed along the path, in mm/min. Choose for your cutter, material and machine; it is not spindle RPM.",
    "V-bit finishing speed along the path, in mm/min.",
    "Maximum requested floor ridge left by the endmill clearing passes, in millimeters.",
    "Allowed remaining detail for the V-bit finishing planner, in millimeters. Smaller values demand finer coverage.",
    "Actual stock thickness, in millimeters. New jobs start at 18 mm; change it to match your material, especially when using stock-bottom Z zero.",
    "Travel height above the original stock top, in millimeters. New jobs use 5 mm. Set it high enough for your real fixtures and stock; this is not machine-coordinate Z.",
    "Maximum endmill depth removed in one pass, in millimeters. Smaller steps require more passes.",
    "Spacing between adjacent endmill clearing passes, in millimeters, not a percentage of diameter.",
    "Downward endmill entry feed, in mm/min. Use a suitable value for the tool's plunge capability.",
    "Spindle rotation speed in revolutions per minute (RPM). Rotation direction is a separate setting.",
    "Endmill cutting diameter in millimeters. Used for path clearance and stock removal, not controller tool numbering.",
    "Usable flute/cutting length in millimeters, not total tool length or tool-table offset. Must support the requested cut depth.",
    "Maximum downward ramp angle in degrees. A shallower ramp needs more horizontal room. Requires a ramp-capable tool.",
    "Entry length in millimeters. This field is reserved and is not used by the current carving workspace.",
    "Full included V-bit angle in degrees (for example 90), not the half-angle. It determines the wall slope.",
    "Flat diameter at the V-bit tip in millimeters. Zero describes a mathematically sharp tip; use the actual cutter geometry.",
    "Largest usable V-bit cutting diameter in millimeters.",
    "Usable V-bit cutting height in millimeters, not total tool length or the controller's length offset.",
    "Maximum vertical depth of a V-bit finishing pass, in millimeters.",
    "V-bit downward entry feed in mm/min.",
    "V-bit spindle speed in RPM; its rotation direction is set separately.",
    "CAM motion approximation tolerance in millimeters. Default 0.01 mm. Smaller values retain finer geometry but can produce more segments and take longer to plan. This is independent of controller G64 smoothing.",
    "Geometry import approximation tolerance. The current workspace uses the artwork import settings rather than this reserved field.",
    "Tolerance used by the planner's geometric verification, in millimeters. Default 0.05 mm. It controls acceptance of geometric error, not cutter diameter or machine calibration.",
    "SVG page X origin in millimeters. The placement maps page coordinates relative to this origin into setup coordinates.",
    "SVG page Y origin in millimeters. Placement uses a bottom-up page axis in setup millimeters.",
    "Artwork rotation in degrees about its placement origin. Positive angles rotate counterclockwise in the setup XY plane.",
    "Uniform artwork scale factor: 1 keeps the imported physical size, 2 doubles it. This also affects Stock XY from SVG page capture.",
    "Planner start X in setup millimeters. Default 0. It helps choose the first approach/path order. Use another point when you want to start near a particular side or feature. It does not set work zero or assert the physical machine's starting position.",
    "Planner start Y in setup millimeters. Default 0. Both X and Y form the planning start point; they are independent of the controller's actual program-start position.",
    "Controller tool number T, an integer such as 3 for T3 M6. This is the cutter's controller/tool-table identifier, not its diameter. Enter the number used by your machine for this physical tool. A machine profile can be complete while a newly selected job tool still needs a number.",
    "Controller tool-length table entry H, an integer, not a length in millimeters. G43 H3 applies the measured offset stored in table entry 3. H often equals T, but verify your controller table. Required only with Tool table compensation; hidden with Macro managed compensation.",
    "Pause after starting the spindle, in seconds, to let it reach speed before cutting.",
    "Minimum number of decimal places in output coordinates. More places reduce rounding error; export may increase precision to preserve small motions. This is distinct from CAM planning tolerance.",
    "LinuxCNC G64 P tolerance in millimeters: allowed blending deviation around programmed path points. Smaller values preserve detail more closely, but may slow motion. Only used in Blend mode.",
    "Recovery save interval. This field is reserved; recovery timing is managed automatically by this workspace.",
    "Controller T number for the V-bit when Combined mode executes it. Use the controller's number for that physical V-bit, independently of the endmill number.",
    "Controller H table entry for the V-bit's measured Z length compensation. This is a table index, not millimeters; used only in Tool table mode.",
    "Left edge of the physical stock rectangle in setup millimeters.",
    "Bottom edge of the physical stock rectangle in setup millimeters.",
    "Physical stock extent along setup X, in millimeters. Page capture uses the full placed SVG page, not just its drawn shapes.",
    "Physical stock extent along setup Y, in millimeters.",
    "Custom work-zero X in setup coordinates. The selected point becomes output X=0 in the machine's chosen work offset.",
    "Custom work-zero Y in setup coordinates. The selected point becomes output Y=0 in the machine's chosen work offset.",
    "Spacing between V-bit finishing passes in millimeters, not a percentage.",
    "Signed height adjustment to the operation top, in millimeters. Positive is upward; cut depth is measured downward from that adjusted top.",
    "Maximum roughing depth layers the planner may create. This is a computation limit, not a desired number of passes.",
    "Maximum clearing loops per roughing layer. Increase only when a valid complex job exceeds the limit.",
    "Maximum roughing motions allowed before planning reports a resource limit.",
    "Feed while ramping downward, in mm/min. Used only with Ramp entry; separate from straight plunge feed.",
    "Maximum number of finishing paths allowed by the planner.",
    "Maximum finishing motion count. This bounds computation and output size.",
    "Maximum curve segments allowed during V-bit planning. Finer tolerances can require more segments.",
    "Maximum depth passes allowed for finishing. Actual passes also depend on depth and stepdown.",
    "Maximum additional finishing cleanup iterations. Zero disables extra cleanup iterations.",
    "Spacing of finishing quality samples in millimeters. Finer spacing inspects more locations and costs more computation.",
    "Maximum finishing quality samples. This is a resource cap, not a machining feed or accuracy value.",
    "Maximum cells used for finishing reachability analysis. Increase only when an otherwise valid job hits this limit.",
    "Number of stock slices used for finishing analysis. This controls the planner's internal stock approximation, not the playback timeline.",
    "Distance in millimeters from the passive knife pivot to its cutting tip. Use the physical blade geometry.",
    "Maximum cutting depth supported by this knife blade, in millimeters. This is a tool limit, not the requested cut depth.",
    "Knife cutting feed in millimeters per minute along the compensated holder path.",
    "Knife plunge feed in millimeters per minute for lowering the blade into material.",
    "Holder feed in millimeters per minute during passive corner swivels. The blade must remain engaged in material.",
    "Maximum depth increment allowed by this tool assignment, in millimeters. Applying a knife profile copies this limit.",
    "Requested depth increment between knife passes, in millimeters. The planner checks it against the tool assignment limit.",
    "Blade engagement below the operation top while swiveling, in millimeters. Lifting completely clear cannot establish passive heading.",
    "A turn at or above this angle calls for a planted swivel at the configured swivel depth. With path simplification enabled, the planner can combine short adjustments along a smooth SVG curve within the motion tolerance.",
    "Optional additional through-cut allowance in millimeters. Leave blank when no extra allowance is intended; confirm physical backing separately.",
    "Optional overlap length in millimeters past closure on a closed knife chain. Open chains do not receive artificial closing segments.",
    "Explicit initial blade heading in degrees counterclockwise from +X, pointing from pivot toward tip. It must match the physical blade alignment.",
    "Signed height offset in millimeters from the selected knife top reference. Positive is upward, negative is downward.",
    "Signed height offset in millimeters from the selected knife bottom reference. A negative stock-top offset sets a cut below stock top.",
    "Facing pass angle in degrees. Only 0 (rows along X) and 90 (rows along Y) ship in this milestone; another angle is rejected with a located reason.",
    "How far past the coverage edge the pass starts, in millimeters, measured to the cutter CENTRE along the pass direction. It is travel, not a coverage request: the coverage itself comes from the requested area plus the margins. On the end every pass enters from this is the clearance a tool that cannot plunge needs, so the more of it, the safer the entry; a tool that cannot plunge is refused when the descent would still reach the stock.",
    "How far past the coverage edge the pass leaves, in millimeters, measured to the cutter centre along the pass direction. It trails the end a pass exits from: a little of it lets the cutter clear the edge at feed instead of stopping on it, and a pass that continues the layer starts where the previous pass ended.",
    "Coverage expansion past the requested area's minimum X edge, in millimeters. The coverage is what has to end up flat: the requested area plus these four margins. Margins change where the tool must cover, not where it starts or stops.",
    "Coverage expansion past the requested area's maximum X edge, in millimeters. Coverage is the requested area plus the margins; travel beyond it is the entry and exit travel.",
    "Coverage expansion past the requested area's minimum Y edge, in millimeters. Coverage is the requested area plus the margins; travel beyond it is the entry and exit travel.",
    "Coverage expansion past the requested area's maximum Y edge, in millimeters. Coverage is the requested area plus the margins; travel beyond it is the entry and exit travel.",
    "Left edge of the requested face rectangle in setup millimeters. The rectangle must have positive width and length.",
    "Bottom edge of the requested face rectangle in setup millimeters. The rectangle must have positive width and length.",
    "Requested face rectangle extent along setup X in millimeters. Coverage beyond this comes only from the margins.",
    "Requested face rectangle extent along setup Y in millimeters. Coverage beyond this comes only from the margins.",
    "Signed height offset in millimeters from the selected face top reference. Positive is upward; the facing depth starts at this adjusted top.",
    "Signed height offset in millimeters from the selected face bottom reference. A negative stock-top offset sets how deeply the face removes material.",
    "Maximum depth increment allowed by this tool assignment. The requested face stepdown is clamped to this tool limit.",
    "Signed height offset in millimeters from the selected profile top reference. Positive is upward; the cut depth is measured from this adjusted top.",
    "Signed height offset in millimeters from the selected profile bottom reference. A negative stock-top offset sets how deeply the profile cuts, and a stock-bottom reference cuts through.",
    "Radial material left on the wall by the rough pass, in millimeters, for the finish pass to remove. Zero is allowed and means the rough pass reaches the finished wall.",
    "Cutting speed along the path for the finish pass, in mm/min. It is separate from the rough pass feed.",
    "Height of the material bridge left under the tab, measured in millimeters up from the physical stock bottom. It must leave stock below the tab top.",
    "Width of the protected band left around each tab, in millimeters. The rough and finish paths both stand off this band.",
    "Number of automatically placed tabs evenly distributed around each selected contour. Use explicit anchors when the position matters.",
    "Preferred distance between automatically placed tabs in millimeters, used when no count is given. A count takes precedence.",
    "Position of one manual tab anchor as a fraction from 0 up to 1 along the contour's canonical start. It is the numeric equivalent of dragging the tab.",
    "Maximum ramp angle for entering the cut at depth, in degrees. The tool must be marked ramp capable; a steeper angle needs a longer entry.",
    "Feed for the ramp entry, in mm/min. It applies only while the tool descends along the loop.",
    "Length of a tangent line lead-in in millimeters. The lead approaches the contour along its tangent, outside the retained side.",
    "Feed for the lead-in, in mm/min. It applies only while the lead is being cut.",
    "Radius of a tangent arc lead-in in millimeters. The arc bulges into the scrap side, so an on-contour selection cannot use it.",
    "Sweep of the tangent arc lead-in in degrees, between 0 and 360. Together with the radius it sets the arc length.",
    "Length of a tangent line lead-out in millimeters. The lead leaves the contour along its tangent after the cut.",
    "Feed for the lead-out, in mm/min. It applies only while the lead is being cut.",
    "Radius of a tangent arc lead-out in millimeters. The arc bulges into the scrap side.",
    "Sweep of the tangent arc lead-out in degrees, between 0 and 360.",
    "Position of the cut start as a fraction from 0 up to 1 along the selected contour's canonical start. It is the numeric equivalent of dragging the start.",
    "The exact position the pass starts at, along the pass direction, in setup coordinates. Used by the 'Start at…' entry choice: it replaces the entry travel, so the panel shows the travel this position implies. It must be at or beyond the pass's own span, or the strip behind it would go unswept. Negative values are ordinary.",
    "How far a knife tip merge may move the resolved polyline, in millimeters. Unset lets the planner spend the motion tolerance it already promises; 0 follows the resolved polyline exactly. It is a path-shape budget, not a machining feed.",
    "Signed offset from the drilling top reference, positive upward. The top is where the hole starts: usually the stock top, or a plane an earlier face operation published.",
    "Signed offset from the drilling bottom reference, positive upward. The default reference is the stock bottom, which reads as a through hole.",
    "Signed offset from the retract height reference, positive upward. The retract (R) plane is where feeding starts and peck retracts return; travel between holes stays at the job clearance plane.",
    "Extra drilling beyond the resolved bottom, in millimeters, so the hole fully breaks through uneven stock or a spoil-board gap. Added on top of the depth-reference choice.",
    "Seconds the spindle keeps cutting at the hole bottom before retracting (G82-style). Zero or empty disables the dwell.",
    "Depth of the first peck, in millimeters. Later pecks shrink by the reduction until the minimum. A peck never lands past the hole's final depth.",
    "Removed from the peck depth after every peck, in millimeters, so deep holes take progressively smaller bites. Zero keeps every peck at the full depth.",
    "The smallest peck depth the reduction may leave, in millimeters. It must not exceed the peck depth.",
    "The chip-break retract distance inside the hole, in millimeters. LinuxCNC's fixed G73 retract is 0.254 mm; full-retract pecking ignores this value.",
    "Drill bit cutting diameter in millimeters. This sets the hole diameter; artwork markers only choose its position.",
    "Usable flute length of the drill bit in millimeters. It must accommodate the planned drilling depth, including any breakthrough or point extension.",
    "Included angle of the drill's conical point in degrees, for example 118. Used to calculate the extra tip depth for full-diameter holes.",
    "Pocket top offset from the selected reference. A top below the original stock surface requires a preceding face covering the selected regions.",
    "Pocket bottom offset from the selected reference. Use a negative offset from operation top for pocket depth; all selected regions share this bottom.",
    "Radius of the cutter-center helix path. Swept diameter equals tool diameter plus twice this radius. It must be smaller than the tool radius to avoid a central plug, and the whole entry must fit within each pocket.",
    "Extra downward Z travel after the pen touches the stock top, in mm. Zero stops at the surface. Set this for the spring travel of the fitted pen holder.",
    "Length in mm to leave undrawn at the end of each closed stroke. Try 0.2 mm for a fineliner. Zero draws the full loop.",
    "Preferred minimum pen-down move length in mm. Smooth runs of shorter segments are joined within half the job motion tolerance. Stroke ends and closure gaps stay fixed. Zero traces every source vertex.",
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_numeric_field_and_machine_contract_control_has_specific_help() {
        for name in FIELDS.iter().chain(
            [
                "Configuration naive CAM tolerance",
                "Contract reference",
                "Contract reviewed",
                "M6 return",
                "Local offsets unused",
                "Length compensation",
                "Library rotation",
                "Z datum",
            ]
            .iter(),
        ) {
            assert!(explanation(name).is_some_and(|s| s.len() > 30), "{name}");
        }
    }
}
