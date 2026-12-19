(FluidNC parking test - one spindle, empty collet, spindle locked out)
(Home first. Check the parking-only m6_macro and clear both travel paths.)
M5
M9
G21 G17 G90 G94
M61 Q0
T2 M6
(MSG,Test only - wait for Hold then press Resume)
M0
M61 Q0
(MSG,Test resumed - staying at park)
M2
