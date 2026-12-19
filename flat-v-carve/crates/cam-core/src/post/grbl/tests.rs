use super::*;
use crate::{
    geometry::Point,
    sequence::{CoolantIntent, ProcessSpindle},
    toolpath::{ArcMove, Interpolation, MotionEffect, MotionPurpose, PlannedMotion},
};
fn profile() -> GrblProfile {
    serde_json::from_str(include_str!(
        "../../../../../fixtures/gui2/grbl-machine.json"
    ))
    .unwrap()
}
fn p(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

#[test]
fn the_same_machine_actions_have_the_same_bytes_and_requirements_for_every_producer() {
    let profile = profile();
    let intent = ProcessIntent {
        spindle: ProcessSpindle::Off,
        coolant: CoolantIntent::Off,
        path_control: PathControlIntent::UseMachineProfile,
    };
    let motion = PlannedMotion {
        id: 0,
        operation_id: "pocket".into(),
        stage_id: "rough".into(),
        tool_id: "tool".into(),
        contour_id: None,
        pass_id: 0,
        layer: 0,
        interpolation: Interpolation::ArcFeed(ArcMove {
            center: Point::new(0., 0.),
            clockwise: false,
        }),
        purpose: MotionPurpose::Rough,
        effect: MotionEffect::MillingSweep,
        start: p(1., 0., 5.),
        end: p(0., 1., 4.),
        feed_mm_min: Some(100.),
        blade_heading_deg: None,
    };
    let generate = |m: &PlannedMotion| {
        let run = Run {
            tool_number: None,
            prompt: None,
            pen_xy_budget: None,
            process: process(&intent, &m.stage_id, &profile).unwrap(),
            motions: std::slice::from_ref(m).into(),
        };
        blocks::program(&[run], &profile, p(0., 0., 0.), 5., 3, 0.0005).unwrap()
    };
    let gcode = generate(&motion);
    let mut other = motion.clone();
    other.operation_id = "profile".into();
    other.stage_id = "finish".into();
    other.purpose = MotionPurpose::Finish;
    assert_eq!(gcode, generate(&other));
    for path_control in [
        PathControlIntent::ExactPath,
        PathControlIntent::BlendWithin { tolerance_mm: 0.01 },
    ] {
        let constrained = ProcessIntent {
            path_control,
            ..intent.clone()
        };
        for m in [&motion, &other] {
            let e = process(&constrained, &m.stage_id, &profile).unwrap_err();
            assert_eq!(e.code, "PROCESS_PATH_CONTROL");
            assert_eq!(e.source_id.as_ref(), Some(&m.stage_id));
        }
    }
    let runs = [Run {
        tool_number: None,
        prompt: None,
        pen_xy_budget: None,
        process: process(&intent, &motion.stage_id, &profile).unwrap(),
        motions: std::slice::from_ref(&motion).into(),
    }];
    for (a, b) in [
        ("G54", "G55"),
        ("G0 Z5\nG0 X", "G0 X"),
        ("G3 ", "G2 "),
        ("I-1", "I-0.5"),
        ("F100", "F99"),
        ("M5", "M3 S1234"),
        ("M2", "M6"),
        ("G17", "G18"),
    ] {
        let altered = gcode.replacen(a, b, 1);
        assert_ne!(altered, gcode);
        assert!(
            blocks::verify(&altered, &runs, &profile, p(0., 0., 0.), 5., 0.0005).is_err(),
            "{altered}"
        );
    }
}

#[test]
fn controller_precision_cannot_turn_a_required_move_into_a_stationary_feed() {
    let profile = profile();
    let m = PlannedMotion {
        id: 0,
        operation_id: "op".into(),
        stage_id: "stage".into(),
        tool_id: "tool".into(),
        contour_id: None,
        pass_id: 0,
        layer: 0,
        interpolation: Interpolation::LinearFeed,
        purpose: MotionPurpose::Finish,
        effect: MotionEffect::MillingSweep,
        start: p(10000., 1., 5.),
        end: p(10000.00001, 1., 5.),
        feed_mm_min: Some(100.),
        blade_heading_deg: None,
    };
    let runs = [Run {
        tool_number: None,
        prompt: None,
        pen_xy_budget: None,
        process: Process {
            spindle: PreparedSpindle::Off,
            coolant: Coolant::Off,
        },
        motions: std::slice::from_ref(&m).into(),
    }];
    assert_eq!(
        blocks::program(&runs, &profile, p(0., 0., 0.), 5., 9, 0.0005)
            .unwrap_err()
            .code,
        "POST_PRECISION"
    );
}

#[test]
fn pen_positions_meet_both_decimal_and_controller_budgets() {
    let profile = profile();
    let m = PlannedMotion {
        id: 0,
        operation_id: "drawing".into(),
        stage_id: "plot".into(),
        tool_id: "pen".into(),
        contour_id: None,
        pass_id: 0,
        layer: 0,
        interpolation: Interpolation::LinearFeed,
        purpose: MotionPurpose::Draw,
        effect: MotionEffect::PenTrace,
        start: p(106.62252773749998, 4.323849408333359, 5.),
        end: p(106.75, 4.5, 5.),
        feed_mm_min: Some(300.),
        blade_heading_deg: None,
    };
    let mut runs = [Run {
        tool_number: None,
        prompt: None,
        pen_xy_budget: Some(0.005),
        process: Process {
            spindle: PreparedSpindle::Off,
            coolant: Coolant::Off,
        },
        motions: std::slice::from_ref(&m).into(),
    }];
    let zero = p(0., 0., 0.);
    let encoded = blocks::program(&runs, &profile, zero, 5., 6, 0.0000005).unwrap();
    let changed = encoded.replace("X106.622528", "X106.622538");
    assert_ne!(changed, encoded);
    assert!(blocks::verify(&changed, &runs, &profile, zero, 5., 0.0000005).is_err());
    runs[0].pen_xy_budget = Some(0.0000001);
    assert!(blocks::verify(&encoded, &runs, &profile, zero, 5., 0.0000005).is_err());
}

#[test]
fn tool_prompts_are_one_bounded_utf8_comment() {
    let prompt = blocks::tool_prompt(2, "Синяя (№2)\nM3; !~?[]%\rКрасная", "id");
    assert_eq!(prompt, "Синяя №2 M3 Красная");
    assert_eq!(blocks::tool_prompt(1, "();!~?", "pen-2"), "pen-2");
    let long_name = "Красная ручка ".repeat(30);
    for n in [1, 10, 100, 1000] {
        let name = blocks::tool_prompt(n, &long_name, "pen");
        let message = format!("(MSG,T{n} - {name})");
        assert!(message.len() <= 79);
        assert!(name.starts_with("Красная ручка") && name.ends_with("..."));
    }
}

#[test]
fn fluidnc_change_forces_reentry_and_restart_even_at_identical_position_and_rpm() {
    let mut profile = profile();
    profile.grbl_tool_change = crate::post::machine::GrblToolChange::FluidNcM6;
    profile.coolant = Coolant::Flood;
    let m = PlannedMotion {
        id: 0,
        operation_id: "op".into(),
        stage_id: "stage".into(),
        tool_id: "tool".into(),
        contour_id: None,
        pass_id: 0,
        layer: 0,
        interpolation: Interpolation::Dwell { seconds: 2. },
        purpose: MotionPurpose::Finish,
        effect: MotionEffect::MillingSweep,
        start: p(3., 4., 5.),
        end: p(3., 4., 5.),
        feed_mm_min: None,
        blade_heading_deg: None,
    };
    let runs = [1, 1, 2].map(|n| Run {
        tool_number: Some(n),
        prompt: Some(format!("Фреза {n}")),
        pen_xy_budget: None,
        process: Process {
            spindle: PreparedSpindle::On {
                direction: crate::post::SpindleDirection::Clockwise,
                rpm: 10000.,
            },
            coolant: Coolant::Flood,
        },
        motions: std::slice::from_ref(&m).into(),
    });
    let zero = p(0., 0., 0.);
    let code = blocks::program(&runs, &profile, zero, 5., 3, 0.0005).unwrap();
    assert_eq!(code.matches(" M6\n").count(), 1);
    assert!(code.contains(concat!(
        "G4 P2\nG4 P2\nG0 Z5\nM5\nM9\nT2 M6\n(MSG,T2 - Фреза 2)\nM0\n",
        "M61 Q2\nG21 G17 G90 G94\nG54\nG0 X3 Y4\nG0 Z5\nM3 S10000\nG4 P1\nM8\n"
    )));
    for (a, b) in [
        ("M61 Q1", "M61 Q2"),
        ("T2 M6", "T3 M6"),
        ("MSG,T2", "MSG,T1"),
        ("Фреза 2", "Фреза 1"),
        ("Фреза 2", "Фреза) M3 ("),
        ("M0\n", ""),
        ("M0", "M1"),
        ("M61 Q2", "M61 Q1"),
        ("M9\nT2", "T2"),
        ("G0 X3 Y4\nG0 Z5", "G0 Z5\nG0 X3 Y4"),
        ("G0 Z5\nM3", "M3"),
        ("M8\nG4 P2", "G4 P2"),
    ] {
        let changed = code.replacen(a, b, 1);
        assert_ne!(changed, code);
        assert!(
            blocks::verify(&changed, &runs, &profile, zero, 5., 0.0005).is_err(),
            "{changed}"
        );
    }
}
