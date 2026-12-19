use cam_core::project::v5;
use cam_gui_runtime::{
    app::Document,
    compute, knife,
    operation_authoring::{self, Kind},
    session::{self, ArtworkCommand, Command},
    sim::ToolSpec,
};
use cam_service::retained::Retained;

fn pens() -> cam_gui_runtime::resources::Catalog {
    cam_gui_runtime::resources::Catalog::decode(
        r#"{
        "schema":1, "id":"pens", "machines":[],
        "library":{"schema_version":1, "revision":1, "tools":[
            {"id":"blue","name":"Синяя 0,5 мм","geometry":{"kind":"pen"},"cutting_presets":[],"pen_presets":[
                {"id":"paper","name":"Бумага","draw_feed_mm_min":300,"lower_feed_mm_min":80,"compression_mm":0.1},
                {"id":"card","name":"Картон","draw_feed_mm_min":180,"lower_feed_mm_min":50,"compression_mm":0.25}
            ]},
            {"id":"red","name":"Красная 0,7 мм","geometry":{"kind":"pen"},"cutting_presets":[],"pen_presets":[
                {"id":"paper","name":"Бумага","draw_feed_mm_min":450,"lower_feed_mm_min":60,"compression_mm":0}
            ]},
            {"id":"plain","name":"Маркер","geometry":{"kind":"pen"},"cutting_presets":[]}
        ]}
    }"#,
    )
    .unwrap()
}

#[test]
fn library_pens_reuse_their_numbers_and_show_the_current_name_in_fluidnc() {
    use cam_core::post::machine::MachineProfile;
    use cam_core::project::v5::{OperationSettingsV5, commands, resources::AssignmentRole};
    use cam_gui_runtime::resources::ResourceCommand as R;

    let catalog = pens();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path id="a" fill="none" stroke="black" d="M1 1L10 1"/></svg>"#;
    let mut job = v5::authoring::from_svg("ink.svg".into(), svg.into(), 0.001).unwrap();
    job = commands::add_operation(&job, commands::NewOperationKind::CenterlinePlot, "a", "A")
        .unwrap()
        .job;
    let pick = knife::chains(&job).unwrap().remove(0).reference;
    job = commands::set_chain_selection(
        &job,
        "a",
        &[v5::GeometryPick {
            artwork_item_id: pick.artwork_item_id,
            kind: v5::GeometryRefKind::Centerline,
            local_geometry_id: pick.local_geometry_id,
        }],
    )
    .unwrap()
    .job;
    for (op, next) in [("a", "b"), ("b", "c"), ("c", "d")] {
        job = commands::duplicate_operation(&job, op, next).unwrap().job;
    }
    for (op, color) in [("a", "blue"), ("b", "blue"), ("c", "red"), ("d", "blue")] {
        let action = R::SelectLibraryTool {
            operation: op.into(),
            role: AssignmentRole::Pen,
            catalog: catalog.clone(),
            tool: color.into(),
        };
        job = action.execute(&job).unwrap();
        let operation = job.operations.iter().find(|o| o.id == op).unwrap();
        let OperationSettingsV5::CenterlinePlot(s) = &operation.settings else {
            unreachable!()
        };
        assert_eq!(s.tool_id, color);
        let p = &catalog.library.tool(color).unwrap().pen_presets[0];
        assert_eq!(s.draw_feed_mm_min, p.draw_feed_mm_min);
        assert_eq!(s.lower_feed_mm_min, p.lower_feed_mm_min);
        assert_eq!(s.compression_mm, p.compression_mm);
    }
    // Changing the profile and overriding a feed must not trigger another M6.
    let job = R::ApplyToolProfile {
        operation: "b".into(),
        role: AssignmentRole::Pen,
        catalog: catalog.clone(),
        tool: "blue".into(),
        preset: "card".into(),
    }
    .execute(&job)
    .unwrap();
    let mut doc = Document::new(job);
    doc.select_operation("b");
    doc.edit(2, "215".into()).unwrap();
    let profile =
        MachineProfile::from_json(include_str!("../../../fixtures/gui2/fluidnc-machine.json"))
            .unwrap();
    let job = R::Machine { profile }.execute(&doc.job).unwrap();
    let mut job = session::open(&job.to_json().unwrap()).unwrap();
    let mut service = Retained::new();
    let (meta, _) =
        session::execute(&mut service, Command::generate(job.to_json().unwrap())).unwrap();
    let handle = meta.report["gui2"]["handle"].as_str().unwrap();
    let mut prepare = |job: &v5::CamJobV5| {
        let (prepared, _) = session::execute(
            &mut service,
            Command::Prepare {
                job: job.to_json().unwrap(),
                handle: handle.to_owned(),
            },
        )
        .unwrap();
        prepared.report["gui2"].clone()
    };
    let output = prepare(&job);
    let code = output["file"]["gcode"].as_str().unwrap();
    assert!(
        code.contains("F300")
            && code.contains("F215")
            && code.contains("F50")
            && !code.contains("F180")
            && code.contains("F450")
            && code.contains("F60")
            && code.contains("F80"),
        "{code}"
    );
    assert_eq!(code.matches("(MSG,T1 - Синяя 0,5 мм)").count(), 2);
    assert!(code.contains("T2 M6\n(MSG,T2 - Красная 0,7 мм)\nM0\nM61 Q2"));
    assert!(code.contains("T1 M6\n(MSG,T1 - Синяя 0,5 мм)\nM0\nM61 Q1"));
    assert_eq!(code.matches("\nM0\n").count(), 2);
    assert!(
        !code
            .lines()
            .any(|l| l.starts_with("M3") || l.starts_with("M4") || l == "M8")
    );
    let manifest = &output["bundle"]["manifest"];
    assert_eq!(manifest["files"][0]["byteLength"], code.len());
    assert_eq!(
        manifest["manualSetup"]["fluidncToolRuns"][1]["toolName"],
        "Красная 0,7 мм"
    );
    job.tools.iter_mut().find(|t| t.id == "red").unwrap().name = "Алая".into();
    let updated = prepare(&job);
    assert!(
        updated["file"]["gcode"]
            .as_str()
            .unwrap()
            .contains("(MSG,T2 - Алая)")
    );
    assert_ne!(
        manifest["processFingerprint"],
        updated["bundle"]["manifest"]["processFingerprint"]
    );
}

#[test]
fn pen_overrides_stay_local_reset_offline_and_reapply_only_on_request() {
    use cam_core::project::v5::{
        OperationSettingsV5, commands,
        resources::{AssignmentRole::Pen, ProfileStatus, assignment_statuses},
    };
    use cam_gui_runtime::resources::ResourceCommand as R;
    fn values(job: &v5::CamJobV5, index: usize) -> (Option<f64>, Option<f64>, f64) {
        let OperationSettingsV5::CenterlinePlot(s) = &job.operations[index].settings else {
            unreachable!()
        };
        (s.draw_feed_mm_min, s.lower_feed_mm_min, s.compression_mm)
    }
    let mut catalog = pens();
    let empty = operation_authoring::empty_job();
    let initial =
        commands::add_operation(&empty, commands::NewOperationKind::CenterlinePlot, "a", "A")
            .unwrap()
            .job;
    let choose = |id: &str| R::SelectLibraryTool {
        operation: "a".into(),
        role: Pen,
        catalog: pens(),
        tool: id.into(),
    };
    let job = choose("blue").execute(&initial).unwrap();
    assert_eq!(values(&job, 0), (Some(300.), Some(80.), 0.1));
    assert_eq!(assignment_statuses(&job)[0].status, ProfileStatus::Applied);
    let job = commands::duplicate_operation(&job, "a", "b").unwrap().job;
    let mut doc = Document::new(job);
    doc.select_operation("a");
    for (field, value) in [(2, "123"), (10, "55"), (126, "0.3"), (127, "0.11")] {
        doc.edit(field, value.into()).unwrap();
    }
    let job = session::open(&doc.job.to_json().unwrap()).unwrap();
    assert_eq!(values(&job, 0), (Some(123.), Some(55.), 0.3));
    assert_eq!(assignment_statuses(&job)[0].status, ProfileStatus::Modified);
    assert_eq!(values(&job, 1), (Some(300.), Some(80.), 0.1));
    assert_eq!(assignment_statuses(&job)[1].status, ProfileStatus::Applied);
    let reset = R::Reset {
        operation: "a".into(),
        role: Pen,
    };
    assert_eq!(reset.clear_fields(&job), vec![2, 10, 126]);
    let job = reset.execute(&job).unwrap();
    assert_eq!(values(&job, 0), values(&job, 1));
    assert_eq!(assignment_statuses(&job)[0].status, ProfileStatus::Applied);
    let switch = R::ApplyToolProfile {
        operation: "a".into(),
        role: Pen,
        tool: "blue".into(),
        preset: "card".into(),
        catalog: catalog.clone(),
    };
    let job = switch.execute(&job).unwrap();
    assert_eq!(values(&job, 0), (Some(180.), Some(50.), 0.25));
    assert_eq!(
        assignment_statuses(&job)[0]
            .applied
            .as_ref()
            .unwrap()
            .name_at_application,
        "Картон"
    );
    catalog.library.revision += 1;
    let p = &mut catalog.library.tools[0].pen_presets[1];
    p.compression_mm = 0.;
    p.lower_feed_mm_min = None;
    let updated = R::Reapply {
        operation: "a".into(),
        role: Pen,
        catalog,
    }
    .execute(&job)
    .unwrap();
    assert_eq!(values(&updated, 0), (Some(180.), None, 0.));
    assert_eq!(values(&updated, 1), (Some(300.), Some(80.), 0.1));
    let plain = choose("plain").execute(&updated).unwrap();
    assert_eq!(values(&plain, 0), (None, None, 0.));
    assert_eq!(assignment_statuses(&plain)[0].status, ProfileStatus::Custom);
    let OperationSettingsV5::CenterlinePlot(s) = &plain.operations[0].settings else {
        unreachable!()
    };
    assert_eq!(s.closure_gap_mm, 0.11);
}

#[test]
fn editor_selection_and_generated_preview_keep_pen_down_at_the_join() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path id="a" fill="none" stroke="black" d="M1 1L10 1"/><path id="b" fill="none" stroke="black" d="M10 1L10 9"/><path id="c" fill="none" stroke="black" d="M11 2h4v4h-4Z"/></svg>"#;
    let job = v5::authoring::from_svg("drawing.svg".into(), svg.into(), 0.001).unwrap();
    let job =
        operation_authoring::apply(&job, operation_authoring::add(Kind::CenterlinePlot, &job))
            .unwrap();
    let mut doc = Document::new(job);
    doc.edit(128, "0.12".into()).unwrap();
    doc.edit(2, "300".into()).unwrap();
    doc.edit(10, "80".into()).unwrap();
    doc.edit(126, "0.2".into()).unwrap();
    doc.edit(127, "0.2".into()).unwrap();
    let refs = knife::chains(&doc.job)
        .unwrap()
        .into_iter()
        .map(|c| c.reference)
        .collect();
    let mut service = Retained::new();
    let (bound, _) = session::execute(
        &mut service,
        Command::Artwork {
            job: doc.job.to_json().unwrap(),
            operation_id: doc.raw.operation.clone(),
            action: ArtworkCommand::PlotSelection { references: refs },
        },
    )
    .unwrap();
    let job = session::open(&bound.job).unwrap();
    let v5::OperationSettingsV5::CenterlinePlot(settings) = &job.operations[0].settings else {
        unreachable!()
    };
    assert_eq!(settings.preferred_move_mm, 0.12);
    let (meta, payload) =
        session::execute(&mut service, Command::generate(job.to_json().unwrap())).unwrap();
    assert_eq!(
        meta.report["gui2"]["checks"]["exportReady"], true,
        "{}",
        meta.report
    );
    let scene = compute::Scene {
        meta,
        payload: std::sync::Arc::new(payload),
    };
    let sim = scene.sim_input().unwrap().unwrap();
    assert_eq!(sim.tools, vec![ToolSpec::Pen]);
    let strokes: Vec<_> = sim
        .motions
        .iter()
        .enumerate()
        .filter(|(_, m)| m.kind == "draw")
        .collect();
    assert_eq!(strokes.len(), 6);
    let first = strokes[2].1;
    let last = strokes[5].1;
    assert!(((last.x1 - first.x0).hypot(last.y1 - first.y0) - 0.2).abs() < 1e-6);
    assert_eq!(strokes[1].0, strokes[0].0 + 1);
    assert!(strokes.iter().all(|(_, m)| m.feed_mm_min == Some(300.)));
}
