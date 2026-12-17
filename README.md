# openProfiler implementation

This repository contains the Tauri desktop app, React frontend, Rust core,
credential broker, hosted account status service and integration tests.

Start with the [openProfiler assembly](https://github.com/opensoft/openProfiler).
It pins this repository at `code/` alongside the
[specifications](https://github.com/opensoft/openProfiler-spec).
Follow the [development prerequisites](https://github.com/opensoft/openProfiler#development)
and run these commands from the root of this repository (`code/` in the assembly).

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo test -p opensoft-open-profiler-core
cargo test -p opensoft-open-profiler-broker
```

See [hosted service setup](crates/open-profiler-account-status/README.md)
and the [broker CLI contract](https://github.com/opensoft/openProfiler-spec/blob/main/docs/broker-cli.md).
Application CI runs here. Windows signing, installer builds and releases run
from the assembly at its pinned code revision.

Review the [contribution guide](https://github.com/opensoft/openProfiler/blob/main/CONTRIBUTING.md)
and [security policy](SECURITY.md). Licensed under [Apache 2.0](LICENSE).
See [NOTICE](NOTICE).
