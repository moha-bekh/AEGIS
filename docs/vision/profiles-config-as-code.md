# Vision: workload profiles and scheduler configuration as code

> 2026-11-23, long term. User: "une étude sur tous les types de workload, pour créer un max de
> profils… un scheduler sur un serveur db ce sera pas le même que sur un serveur web… configurable
> par le sysadmin… config as code, YAML ou autre, multi-format… un peu comme on setup une image".

## Where we start
- `aegis-sched start` has 131 options; `--profile p10` is the only named bundle (the default).
- `--roles FILE` already maps processes to classes (`scheduler/roles/*.roles`: Witcher 3,
  Phase 16 media…). Server options exist (`--server`, `--cgroup-weight`, `--cgroup-max`),
  games (`--gpu-fg-gfx`), inference (`--gpu-fg-compute`), next streaming (STREAM-00).
- Every option has an ADR and a measurement; most are opt-ins because they cost elsewhere. That is
  exactly what profiles are for: an opt-in that is wrong in general can be right for one machine role.

## The idea
1. **A workload study** (paper 3 material): for each machine role (desktop, gaming, streaming,
   web/API server, OLTP database, analytics/batch, CI/build farm, inference, HPC, VM host, edge),
   its reference workloads, its success metric (frame pacing, p99, throughput, deadline misses,
   energy), and which Aegis mechanisms help or hurt. Output: a profile per role, each with its
   measured gain against EEVDF and against `p10`.
2. **Profiles as data, not code**: a profile is a named set of option values plus process rules.
   Profiles compose (`extends: server`), so a sysadmin writes only the difference.
3. **Configuration as code**: one declarative file, versioned with the machine's other config
   (Ansible, NixOS, cloud-init, image build):
   ```yaml
   apiVersion: aegis/v1
   profile: server-db          # built-in base
   extends: [server]
   options:
     lat_cpu_cap_pm: 700
     cgroup_weight: true
   rules:                      # first match wins; like today's --roles
     - match: {comm: postgres, cgroup: /system.slice/postgresql.service}
       class: latency
     - match: {cgroup: /batch.slice}
       class: background
   ```
   Same schema in YAML, TOML or JSON (one serde model, several parsers); a JSON Schema published
   for editors and CI.
4. **Operator workflow**, borrowed from infrastructure tools:
   - `aegis-sched validate FILE` (schema, ranges, conflicting options),
   - `aegis-sched plan FILE` (effective configuration after `extends`, which running processes
     each rule would match, diff against the running one),
   - `aegis-sched apply FILE` (load, or hot-reload what can change at run time),
   - `aegis-sched explain PID` (which rule and class a task has, and why).
5. **Adaptive stays the default**: with no file, Aegis classifies on its own as today. A profile
   sets priors and limits; it does not turn Aegis into a static priority table.

## Order (after paper v1)
1. Config file for what exists (options + roles), validate/plan/apply/explain; no new policy.
2. The workload study, one role at a time, with the staged ladder; each profile ships only with
   its measurement.
3. In-kernel variant: the same file drives the `AEGIS_*` features and tunables of `linux-aegis`
   (sysfs/debugfs), so one configuration works with or without sched_ext.
