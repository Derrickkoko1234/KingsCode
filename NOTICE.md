# Third-Party Attribution & Trademark Notice

KingsCode is an independent, unofficial open-source project. It is not affiliated with, endorsed by, sponsored by, or maintained by T3 Tools, Inc.

## Attribution

KingsCode's web UI (`apps/web`), its TypeScript workspace packages (`packages/*`), and the license-manifest generator (`scripts/lib/third-party-licenses.ts`, `third-party-licenses/`) are a fork of [`pingdotgg/t3code`](https://github.com/pingdotgg/t3code) `v0.1.13` (commit `bc0f04da94f64b5e487c598761a43b4cf06b2ac9`), MIT-licensed source code Copyright (c) 2026 T3 Tools Inc. That copyright and permission notice is preserved in [LICENSE](./LICENSE). The fork's scope is recorded in [docs/phase0-audit.md](./docs/phase0-audit.md).

The Rust daemon (`crates/*`), the Tauri desktop shell (`apps/desktop`), and the KingsCode adapter between them and the forked UI (`apps/web/src/client`) are original KingsCode code.

Other bundled third-party code keeps its own license next to it, for example:

- `apps/web/src/terminal/ghostty/fonts/LICENSE` (MIT, Ryan L McIntyre)
- `native/libghostty-vt/LICENSE` (MIT, Mitchell Hashimoto and Ghostty contributors), the pinned upstream key-event header that the vendored terminal WebAssembly is checked against
- `apps/web/src/components/files/office/LICENSE.opencode` (MIT, opencode)

## Trademarks and excluded assets

T3 Code, T3 Connect, and T3 Tools wordmarks, logos, application icons, and brand assets have been replaced with KingsCode identifiers and assets. Some code still names external T3 services it can talk to (for example T3 Chat, the "T3 Code for GitHub" app, or `t3.codes` URLs); those names refer to those services and imply no endorsement.

Assets without an open-source license are not included in this repository:

- Apple device models used for the optional 3D device frame (`apps/web/src/components/device/models/*.glb`). Without them the app shows no device frame.
- The upstream patch for the proprietary `@cursor/sdk` package.
