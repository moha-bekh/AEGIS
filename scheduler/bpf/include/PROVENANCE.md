# Provenance of vendored headers

Copied verbatim from Linux stable **v7.3.5** (commit 988117cc1bb17338c586a4e21ade88b5397eac33; v7.2.11 a2de78ee until 2026-11-21),
`tools/sched_ext/include/{scx,bpf-compat}`, GPL-2.0. Same version as the running kernel
(7.3.5-arch1-1), so kfunc names, enums and `struct sched_ext_ops` match.

Do not edit. To update: bump scripts/third-party.lock, re-run scripts/fetch-third-party.sh,
re-copy, and re-run `make test` (tests check these hashes against third_party/).

```
a799f72ce734e19f51947d138681d071e1575c5958fb06344eb07568159a6c17  ./bpf-compat/gnu/stubs.h
4d54d3c5486be7a1c1a74151a3dbcbd63430eb18011ffec897e7ec1bc31dcce4  ./scx/bpf_arena_common.bpf.h
418127709cc6a4bf9d6f64d9c9c4c9d417963a0654a04b569e963601cdfe9554  ./scx/bpf_arena_common.h
420b200e7b24823457cd41534c6c8d727981215d3285080d0ba13ab789ef4b34  ./scx/cid.bpf.h
c237be689ae96f72db7dfee112883710f4de7ae46fc9628ce158fc7dbc4adee8  ./scx/common.bpf.h
c371ac7d18f7819e73c33a6ad6a2c802a885cf78caac3252d8832196bd9e3cef  ./scx/common.h
42c8aa2842f5c3ec6613838b84deff56b63ffe90f55b732221a0daf712589dde  ./scx/compat.bpf.h
c31006136d1eea216d948d03a150d4ec6d69631346fc9e304a8a53e5963d779a  ./scx/compat.h
d97449e28971736c4b23a59fadbd594854fc32c5b4c5db9a90a0fab4a53c906c  ./scx/enum_defs.autogen.h
6cb065bf7d978299a3be59bbd9eadbd9e7f747521d4c47018f4e57817b7f908c  ./scx/enums_abi.autogen.h
e1df1af6c4472791f75c8e782d01439c260c5ca9ee757f3e25c6b8f9d7809530  ./scx/enums.autogen.bpf.h
23d1ccdd4a16c0aca4d8f9f70413e682514be1eee05bbae1853121f042b3bc71  ./scx/enums.autogen.h
b7e75ff4337edcbb16f38bdf32a7c0caecba985366116129319592ec05eecb0d  ./scx/enums.bpf.h
e5cf3baa5d782c33942212481c678e98346d65d9779c6c29e9e660786e88abd5  ./scx/enums.h
b52a33b8373d7446b54be481073a924a4c31bfc9558abee0fe91d9b48531e5b6  ./scx/user_exit_info.bpf.h
579c012109194bf39961d5e0c69860bc6d3fc0c48eb365e58b1259b6390eff61  ./scx/user_exit_info_common.h
a7f43a59578082822e6b93ff5cc43ec19e14103436a378d2780f3d93549b9761  ./scx/user_exit_info.h
```
