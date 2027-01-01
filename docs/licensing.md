# Third-Party Licensing and Compliance

Forgra is distributed under the [Mozilla Public License, v. 2.0](../LICENSE) (MPL 2.0), with copyright © 2026–2027 Alain Espinosa. The root [`LICENSE`](../LICENSE) contains the complete, unmodified official MPL 2.0 text, and [`Cargo.toml`](../Cargo.toml) declares `license = "MPL-2.0"`. Forgra uses standard MPL 2.0 without invoking the optional "Incompatible With Secondary Licenses" provision.

Forgra's original source code, documentation, prompts, fixtures, configuration, and original screenshot content are covered by MPL 2.0, including earlier revisions back to the initial commit. Per MPL Exhibit A, the shared license notice is maintained in the [README License section](../README.md#license) and this repository-level documentation rather than repeated in every source file; individual Rust files remain unchanged.

This guide records third-party material, attribution requirements, and the review steps expected for future changes.

## nvim-web-devicons

The compiled file icon catalog in [`src/tui/explorer/icons/catalog.rs`](../src/tui/explorer/icons/catalog.rs) derives 499 extension entries and 222 filename entries from [nvim-web-devicons at revision `a4ae0b8c865d28e45eb364168ec0548cc54ab82b`](https://github.com/nvim-tree/nvim-web-devicons/tree/a4ae0b8c865d28e45eb364168ec0548cc54ab82b). The existing MIT notice at the top of that file is preserved verbatim and matches the upstream [LICENSE at that revision](https://raw.githubusercontent.com/nvim-tree/nvim-web-devicons/a4ae0b8c865d28e45eb364168ec0548cc54ab82b/LICENSE).

Forgra's original catalog additions — including Forgra-specific rules, added keys, and Unicode labels — are MPL 2.0. Upstream-derived entries and material retain their MIT terms and copyright notice. The complete upstream notice is:

```text
MIT License

Copyright (c) 2023 nvim-tree

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

When refreshing the catalog, keep the pinned revision, notice, and separate MPL 2.0 scope for Forgra additions accurate. The catalog update procedure is documented in [Explorer icons and repository views](tui.md#repository-views).

## Nerd Fonts

Forgra references Nerd Fonts 3.3 glyph codepoints and names for its optional `nerd` icon mode, but it does not bundle or redistribute font files. Users install a compatible monospace font separately from [Nerd Fonts 3.3](https://github.com/ryanoasis/nerd-fonts/releases/tag/v3.3.0). Nerd Fonts and the individual patched fonts retain their respective upstream licenses and are separately obtained under those terms.

## External AI harnesses

Forgra launches user-installed Codex, Antigravity, OpenCode, Muse Code, Claude Code, and GitHub Copilot command-line harnesses. The user-installed GitHub CLI (`gh`) is also invoked externally without bundling. Forgra does not bundle or redistribute those harnesses, their SDKs, or their provider services. Each external harness, service, and associated name, logo, or trademark retains its own license, terms of service, and trademark policy, and must be obtained and used separately under those terms.

## Cargo dependencies

Cargo dependencies are not vendored into this repository. The locked dependency graph is recorded in [`Cargo.lock`](../Cargo.lock), and each dependency retains its own license and attribution requirements. Dependencies are separately obtained from their upstream registries or sources.

At the time of the source-release licensing review, the locked graph contained 537 external packages, all of which declare license metadata. The reviewed expressions include permissive single licenses, combined `AND` expressions, alternative `OR` or `/` expressions, and less common licenses such as `Unicode-3.0`, `Unicode-DFS-2016`, `BSL-1.0`, `CDLA-Permissive-2.0`, `MIT-0`, `Unlicense`, `WTFPL`, `0BSD`, `CC0-1.0`, `Zlib`, `ISC`, `BSD-2-Clause`, `BSD-3-Clause`, `Apache-2.0 WITH LLVM-exception`, the alternative `LGPL-2.1-or-later` option alongside `MIT` and `Apache-2.0`, and `Apache-2.0 OR GPL-2.0-only` (via `self_cell`). Reviewing these expressions did not identify a licensing blocker for this source-only release.

To inspect dependency license metadata for the locked graph, run:

```sh
cargo metadata --locked --all-features --format-version 1
```

Inspect every package's `license` and `license_file` fields, including combined, alternative, and uncommon expressions. When updating dependencies, preserve `Cargo.lock`, confirm that new or updated packages declare licenses, and check whether their license texts require notices in documentation or distribution materials.

## Dashboard screenshot

The dashboard screenshot at [`docs/images/forgra.png`](images/forgra.png) is retained in the repository and displayed in the [README](../README.md). Forgra's original content in the capture — including its TUI layout, rendered interface, task text, and workspace content — is covered by MPL 2.0 with the owner's permission.

The screenshot also displays Microsoft Windows Terminal window interface elements, such as the tab strip, title bar, window frame, and caption buttons, and references third-party product names, models, and trademarks such as Codex, Antigravity, OpenCode, and their providers. Those Microsoft interface elements and third-party trademarks are not Forgra original content, are not licensed under MPL 2.0, and remain the property of their respective owners. They appear only as factual context showing Forgra running in its supported terminal environment and must not be reused to suggest endorsement or affiliation.

## Contribution licensing expectations

By submitting a contribution to Forgra, you confirm that you have the authority to license your original contribution and agree that it is provided under MPL 2.0. Do not submit code, documentation, prompts, fixtures, configuration, assets, or data copied from another project unless its license is compatible with MPL 2.0, all required notices and attribution are included, and this guide is updated.

If a contribution includes third-party material, identify the source, pinned revision, license, required notices, and any modifications. Preserve existing notices such as the nvim-web-devicons MIT notice, do not add conflicting license headers or restrictive terms, and clearly separate third-party terms from Forgra's MPL 2.0 scope.

## Review checklist

Use this repeatable checklist when adding dependencies, importing code, adding assets, or changing attribution:

1. **Identify provenance and authority:** Record the origin, author or publisher, pinned revision or version, and why the material is needed. Confirm that the license terms and contribution authority are documented.
2. **Review the license:** Read the complete license and any `NOTICE`, `COPYING`, or attribution files. Check compatibility with MPL 2.0 and source release, and flag copyleft, notice, patent, trademark, non-commercial, or field-of-use terms for review before merging.
3. **Review Cargo dependencies:** Update `Cargo.lock`, run `cargo metadata --locked --all-features --format-version 1`, inspect `license` and `license_file` for every added or changed package, review combined, alternative, and uncommon expressions, and confirm no undeclared or missing licenses were introduced. Avoid vendoring or committing dependency binaries or generated assets unless their notices are added.
4. **Review imported code and prompts:** Prefer separate, optional integrations over copying third-party code. If code, prompts, schemas, or fixtures are imported, record the source revision, retain the upstream license and notices, document modifications, and keep third-party material clearly distinguished from Forgra's MPL 2.0 code.
5. **Review assets and screenshots:** Confirm that icons, fonts, images, sample content, and screenshots may be redistributed and modified. Add required attribution, preserve upstream license texts, separate third-party interface elements or trademarks from Forgra original content, and check that no endorsement is implied.
6. **Update attribution documentation:** Add complete, verbatim notices and pinned revisions to this guide, link the upstream license where useful, update the README or other references as needed, and keep the root `LICENSE` unmodified.
7. **Verify the change:** Compare `LICENSE` with Mozilla's canonical text, run `git diff --check`, validate Markdown links and anchors, recheck `cargo metadata` output, and confirm existing notices (including the nvim-web-devicons MIT notice) are unchanged.

## Future binary distribution

This repository is prepared for a source-only public release. Distributing compiled binaries, installers, or packages requires an additional review before release: inventory dependency notices and license texts that must accompany binary distributions, confirm any notice or attribution obligations for bundled assets, and satisfy MPL 2.0 source availability obligations for the executable form, including informing recipients how to obtain the corresponding Source Code Form. Do not treat this source-release checklist as sufficient for a future binary or package distribution.
