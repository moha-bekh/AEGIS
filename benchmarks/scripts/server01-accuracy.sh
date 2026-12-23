#!/usr/bin/env bash
# SERVER-01 H-A.1: per-group CPU time from --groups against the scopes' cpu.stat, same window
cd ~/dev/AEGIS
SYN=$PWD/target/release/synth-load; O=${1:?usage: server01-accuracy.sh OUTDIR}; mkdir -p "$O"
sudo -n target/release/aegis-sched start --groups --duration 60 > $O/loader.log 2>&1 &
for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && break; sleep 0.1; done
systemd-run --user --scope --quiet --collect --unit s01-api-$$ -- chrt -e 0 $SYN svc --stages api:4:10,work:8:40,db:2:20:lock --clients 32 --duration 14s > $O/svc.json 2>/dev/null &
systemd-run --user --scope --quiet --collect --unit s01-batch-$$ -- chrt -e 0 stress-ng --cpu 12 --timeout 14s > /dev/null 2>&1 &
sleep 3
u() { awk '$1=="usage_usec"{print $2}' /sys/fs/cgroup$(systemctl --user show -p ControlGroup --value $1)/cpu.stat; }
id() { stat -c %i /sys/fs/cgroup$(systemctl --user show -p ControlGroup --value $1); }
A=s01-api-$$.scope; B=s01-batch-$$.scope
echo "{\"api_id\":$(id $A),\"batch_id\":$(id $B)}" > $O/ids.json
cp /run/aegis-sched/stats.json $O/s0.json; echo "$(u $A) $(u $B) $(date +%s.%N)" > $O/u0
sleep 8
cp /run/aegis-sched/stats.json $O/s1.json; echo "$(u $A) $(u $B) $(date +%s.%N)" > $O/u1
wait %2 %3 2>/dev/null
sudo -n target/release/aegis-sched stop > /dev/null 2>&1; wait
cat /sys/kernel/sched_ext/state
