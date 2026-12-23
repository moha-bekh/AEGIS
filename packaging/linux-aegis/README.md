# linux-aegis (plan step 10)

Linux 7.3.5 with the Aegis policy written into the fair class (EEVDF), every `AEGIS_*` scheduler
feature on from boot (`CONFIG_SCHED_AEGIS_DEFAULT=y`). No sched_ext, no daemon: the scheduler is
the kernel's own. Patches: `vm/kfair/patches/aegis-fair-7.3` (KERN-01, `docs/kernel/KERN-01.md`).

## Build (no root, installs nothing)
```
packaging/linux-aegis/prepare-sources.sh     # v7.3.5 tree, patches, running kernel's config
cd packaging/linux-aegis
makepkg                                      # or: PAHOLE=/path/to/pahole makepkg --nodeps
```
Differences from Arch's `linux` config: `SCHED_AEGIS_DEFAULT=y` only; vanilla v7.3.5 (without
Arch's few downstream patches).

## Install (the user's decision: kernel + reboot)
1. `sudo pacman -U linux-aegis-*.pkg.tar.zst linux-aegis-headers-*.pkg.tar.zst`.
   The mkinitcpio hook builds `/boot/EFI/Linux/arch-linux-aegis.efi` (own preset); `arch-linux.efi`
   and the default boot entry are not touched.
2. NVIDIA: `nvidia-open` is built for `linux` only. Before booting linux-aegis with the GPU,
   switch to `nvidia-open-dkms` (it builds the module for every installed kernel, both included).
3. Boot it **once**: `systemctl reboot --boot-loader-entry=arch-linux-aegis.efi`. If anything
   fails, the next reboot returns to the stock kernel. This host is reached over Tailscale SSH on
   Wi-Fi only: do it with someone at the machine.
4. Check: `uname -r` ends in `-aegis`; `/sys/kernel/debug/sched/features` lists `AEGIS_CLASSIFY`
   and the others without `NO_`; `/sys/kernel/debug/sched/aegis_stats` counts.

## Turning it off without rebooting
`echo NO_AEGIS_CLASSIFY | sudo tee /sys/kernel/debug/sched/features` (and the same for every other
`AEGIS_*`) gives plain EEVDF. sched_ext still works on this kernel: `aegis-sched` can be loaded as
usual on top (it replaces the fair class for its tasks).
