# libghostty-vt pin

Single source of truth for the upstream [Ghostty](https://github.com/ghostty-org/ghostty)
revision behind the vendored web terminal WebAssembly
(`apps/web/src/terminal/ghostty/vendor/ghostty-vt.wasm`).

- `VERSION` is the pinned upstream commit. `apps/web/scripts/build-libghostty-wasm.sh` builds
  from it, and `runtimeAbi.test.ts` checks the revision embedded in the wasm against it.
- `include/ghostty/vt/key/event.h` is the upstream header at that revision, copied verbatim.
  `keyCodes.test.ts` checks our W3C-code to `GhosttyKey` table against its enum.
- `LICENSE` is the upstream MIT license (Mitchell Hashimoto, Ghostty contributors).

When bumping the pin, update `VERSION`, re-copy the header from the same commit, and rebuild the
wasm with `pnpm --filter @kingscode/web build:ghostty-wasm`.
