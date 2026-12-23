# INF-05: the aegis-infer prototype (closed)

Axis B of the inference programme (ADR 0031) was explored in a separate local
repository, `aegis-infer`, on 2026-11-20. That repository
was never published and has been deleted; its documentation is kept here.

**Verdict: NO-GO.** On the measured calibration `cal-3b-v3`, every scheduling
policy studied (StepCap, LoadCap, priority-burst and the baseline) served
0.58-0.60 requests per second: no policy beat the baseline.

Files:

- `aegis-infer-README.md`: what the prototype did and how it ran
- `inf-05-sim.md`: the simulation study and its results
- `calibration.md`: the cost model and its calibration on a 3B model
- `real-gpu-check.md`: the check against a real GPU
- `aegis-lessons.md`: which Aegis lessons were carried over

Links in these files to `results/`, `scripts/` or code point into the deleted
repository and no longer resolve.
