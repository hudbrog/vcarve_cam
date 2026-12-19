# Grbl 1.1 export

Select **Create Grbl 1.1 machine** in the GUI machine library or apply the example profile from the CLI. Use a three-axis mill configured for spindle mode. Set clearance above stock in **Stock & work zero**. The profile selects the work coordinate system (G54–G59), minimum decimal places, spindle spin-up dwell and coolant. Select flood only on a machine equipped for it. Enable counterclockwise spindle support only if the spindle and wiring provide it. [Grbl configuration](https://github.com/gnea/grbl/wiki/Grbl-v1.1-Configuration)

From `flat-v-carve`, these commands export the supplied two-pocket job into a new directory.

```powershell
cargo run --locked -p cam-app -- collection apply-machine fixtures/pocket/two-pockets.job.json --profile fixtures/gui2/grbl-machine.json --name Router --output configured-grbl.json
cargo run --locked -p cam-app -- collection export configured-grbl.json --output grbl-output
```

## Separate files (default)

**Run the files in manifest order on the same stock.** Each numbered `.nc` file covers consecutive stages using one physical tool. The manifest lists the job tool ID, work frame, job datum, clearance in work coordinates and the files that precede it. Before each file fit the specified tool, preserve the work XY origin, establish work Z for that tool against the job datum, and provide a clear vertical path to clearance. The procedure assumes inactive G92 shifts and tool-length offsets. Each file establishes its modes, positions Z before XY and ends at clearance with spindle and coolant off.

The CLI also accepts `--through <operation-id>` for an enabled prefix and `--layout one` for a single-tool scope. The GUI saves all programs, `manifest.json` and `report.json` in one ZIP. A returning tool gets a new file at its position in the sequence.

## FluidNC M6 with manual changes

In a Grbl machine profile or the job's **Machine → Controller** section, choose **Tool changes → FluidNC M6 (one .nc)**. Apply the library profile to the job if you edited it in the library. The GUI saves `sequence.nc` directly. Existing profiles keep **Separate files (ZIP)**.

**Check tool length first.** This mode assumes one spindle, repeatable homing and the same effective tool length after each change. It performs no probing or length compensation. If the tip height changes in your collet, use separate files and touch off Z for each tool. FluidNC also has an [assisted mode with a fixed tool setter](https://github.com/bdring/fluidnc-wiki-content/blob/main/features/atc_manual.md) that runs its own change cycle. Combining that cycle with this mode would add a second pause.

### Configure the spindle

1. Home all axes and read **machine coordinates** (MPos) in WebUI. Choose a reachable Z above the job clearance, stock and clamps along both travel paths. Choose a reachable XY point with room to change the tool, away from switches. The signs depend on [homing and travel settings](https://github.com/bdring/fluidnc-wiki-content/blob/main/config/homing_and_limit_switches.md).
2. In the active FluidNC YAML, add `m6_macro` **inside the existing spindle section**, at the same indentation as `tool_num`. Use a single spindle with no `atc` assigned. The macro only parks the spindle. The file provides the pause, tool confirmation and return moves. See [spindle configuration](https://github.com/bdring/fluidnc-wiki-content/blob/main/config/config_spindles.md) and [macro syntax](https://github.com/bdring/fluidnc-wiki-content/blob/main/config/macros.md).

   **Example only.** This assumes Z is near the top at −5 mm and both X and Y are accessible at +5 mm. Substitute your verified MPos values before use. Each `G53` applies to its own move. The `&` separators belong in the configuration file.

   ```yaml
   m6_macro: G21 G90&G53 G0 Z-5&G53 G0 X5 Y5
   ```

3. Save and restart FluidNC. Home again. With spindle power isolated, no stock or tool fitted and a clear travel path, run [fluidnc-park-test.nc](fluidnc-park-test.nc) from the SD card in WebUI. **This test moves the axes via your macro.** It records an empty spindle, requests T2, waits for Resume and records the empty spindle again. Leave the collet empty. Verify Z rises first, the machine parks, the controller stays in Hold and Resume ends the test at the parking point.
4. Dry-run a complete export with the spindle locked out. Check that Resume returns XY at parking height before lowering Z. Abort if parking or holding fails. CAM readback cannot verify the machine's macro, travel or physical interlocks.

### Run the job

Fit the first tool (T1), set work XY and Z for the selected G54–G59 frame, and start with G92 and length offsets inactive. Check the tool order displayed at export. Numbers are local to this program, assigned by first use of each job tool ID. A → A → B → A becomes T1 → T2 → T1 with two stops. A single-tool program needs no M6 or pause.

The initial tool gets an informational message without a pause. Each change has a message such as `(MSG,T2 - Красная ручка 0,7 мм)` immediately before `M0`. The name comes from the [job tool copied from the library](tool-library.md#pens-for-centerline-plot). The full name stays in the manifest. The postprocessor replaces unsupported characters with spaces and shortens long names at UTF-8 character boundaries to fit a 79-byte line. Executable blocks remain ASCII.

To check your WebUI, run [the message test](fluidnc-pen-message-test.nc) from the SD card with the machine idle. It shows a Russian name and waits for Resume without calling M6 or commanding motion or spindle start. Look in the terminal. A popup depends on your WebUI and extensions.

The program records T1 with `M61 Q1`. At a change it retracts to work clearance, stops spindle and coolant, calls `Tn M6` to park, displays the requested T number and executes `M0`. The stop stays in the file even if the macro is absent. See [FluidNC tool selection](https://github.com/bdring/fluidnc-wiki-content/blob/main/features/atc.md) and the [v4.1.1 pause implementation](https://github.com/bdring/FluidNC/blob/v4.1.1/FluidNC/src/GCode.cpp#L1948-L1964).

Wait for **Hold** and a complete stop before approaching. Follow the machine's isolation procedure to prevent unexpected spindle or axis movement. A software pause alone cannot do this. If isolation resets the controller or loses position, use separate files. Fit the requested tool, remove wrenches, clear the machine, restore operation and use **Resume / Cycle Start** in WebUI. The program records the tool with `M61 Qn`, restores modes and the work frame, returns at the raised Z, then sets entry Z and restarts the required process.

The [sample profile](../../flat-v-carve/fixtures/gui2/fluidnc-machine.json) sets `"grbl_tool_change": "fluidnc_m6"`. The CLI defaults to one program with that profile. The manifest's file entry identifies the initial tool and `manualSetup.fluidncToolRuns` lists each run in order. Use `--layout sequential` to request the original split explicitly.

```powershell
cargo run --locked -p cam-app -- collection apply-machine fixtures/gui2/flower.job.json --profile fixtures/gui2/fluidnc-machine.json --name FluidNC --output configured-fluidnc.json
cargo run --locked -p cam-app -- collection export configured-fluidnc.json --output fluidnc-output
```

## Output checks

Centerline Plot runs with Grbl's native motion planner, spindle off and coolant off. The exporter checks that pen lifts and drawing moves survive coordinate rounding and that open strokes keep their endpoints distinct.

The writer consumes rapid, linear, XY circular/helical and dwell actions with explicit feed, spindle and coolant requirements. A stage that requires exact-path control or a specific blending tolerance still reports a capability error. Grbl 1.1 accepts `G61` and leaves its planner behavior unchanged. [Grbl 1.1h command parser](https://github.com/gnea/grbl/blob/v1.1h.20190825/grbl/gcode.c)

Readback checks the actual blocks, including work coordinates, arc geometry, process state, Grbl numeric precision and the 79-character executable block limit. Qualification of a particular machine also requires checking its settings, tool-change procedure and measured cuts. [Grbl check mode](https://github.com/gnea/grbl/wiki/Grbl-v1.1-Commands#c---check-gcode-mode)
