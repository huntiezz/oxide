# Oxide Workbench

Oxide Workbench is an optional desktop application for extensions that need the upstream VS Code APIs. It builds [Code – OSS 1.151.1](https://github.com/microsoft/vscode/tree/5333c1dd678257d8b3d71cbd683e0923ad2d3d0d) with its Electron renderer, Node extension host, language services, debug adapters and workbench UI. The primary [Oxide editor](../README.md) runs in Rust. These two applications have separate settings, extensions and undo histories.

## Open a project

Extract the archive next to the native Oxide executable, keeping the `workbench` directory intact. On macOS, place it next to `Oxide.app`. You can also launch Workbench directly.

| Platform | Executable inside the ZIP |
| --- | --- |
| Windows | `workbench/Oxide Workbench.exe` |
| Linux | `workbench/oxide-workbench` |
| macOS | `workbench/Oxide Workbench.app/Contents/MacOS/Oxide Workbench` |

Use **Oxide Workbench** from the native editor. To go back, open the Workbench Command Palette and choose **Oxide: Open in Native Editor**. The bridge opens saved files and projects and converts the cursor position between UTF-16 and Unicode scalar columns. It prompts before switching from a modified file. Use `OXIDE_WORKBENCH_BINARY` and `OXIDE_NATIVE_BINARY` to supply absolute paths for a custom installation.

The upstream desktop UI uses Dark 2026, smooth cursor and list movement, and 1,261 bundled Material icons. Run **Preferences: Color Theme** or **Preferences: File Icon Theme** to switch. Display refresh and the platform compositor limit the visible frame rate.

## Extensions and privacy

Open **Extensions** to search [Open VSX](https://open-vsx.org/) or use **Extensions: Install from VSIX** for a package you trust. Registry downloads use the [Eclipse Open VSX verification library](https://github.com/eclipse-openvsx/openvsx/blob/main/cli/README.md#verify-a-downloaded-package). The adapter checks the package signature and manifest against the pinned [production public key](https://open-vsx.org/api/-/public-key/14ccb407-4e79-41ed-be5a-6d608325c45a). A future registry key rotation will require an updated build. The standard Workbench signature policy stays enabled.

Availability differs from Microsoft's marketplace. Some extensions depend on vendor-specific accounts, proposed APIs, remote services, native binaries or licenses. This distribution excludes the bundled Copilot service, its CLI runtime and Microsoft product update channels. The upstream extension APIs remain available, including webviews, tasks, notebooks and debugging. See [Open VSX integration guidance](https://github.com/eclipse-openvsx/openvsx/wiki/Using-Open-VSX-in-VS-Code).

This build removes first-party telemetry transports, extension installation reports, experiment clients and crash reporter initialization. Desktop and service machine IDs are generated in memory each run. Imported preferences cannot re-enable those transports. Built-in extension bundles use local, disabled reporting implementations. Automatic extension update checks are off by default.

Registry searches and downloads still contact the registry. Language tools, sign-in and third-party extensions may make independent network requests. Inspect the publisher, source and permissions of any extensions you choose to run.

## Build for the current host

Use Git, Node.js `24.22.3`, pnpm `12.26.0`, Python 3.11 or newer, tar and the [upstream native build prerequisites](https://github.com/microsoft/vscode/wiki/How-to-Contribute#prerequisites). Use Visual Studio 2026 C++ tools and the Windows SDK on Windows, Xcode on macOS, and GTK, X11, libsecret, Kerberos and Xvfb development dependencies on Linux. Use a short build path outside your profile so native debug strings do not contain personal paths.

From the Oxide checkout, choose a fresh release output directory. The script creates an isolated upstream checkout under the specified parent and leaves it for inspection.

```powershell
python -B compatibility/build.py --build-parent C:\ --output workbench-release --gallery
```

```sh
python3 -B compatibility/build.py --build-parent /tmp --output workbench-release --gallery
```

The optional `--gallery` check downloads a pinned, declarative MIT theme, verifies the registry signature, installs it into a disposable CLI profile and uninstalls it. The build always needs network access to fetch pinned source, package dependencies and the registry public key.

The build checks the tag against the full commit hash, installs upstream dependencies with the frozen lockfile and validates every replacement before applying the source changes. The scripts fetch and hash the icon package, offline verifier and platform-specific ZIP reader dependencies. The release step builds the matching native target, packages the bridge and notices, checks integrity, writes a `workbench/` ZIP and runs the integration suite from its extracted contents before writing a SHA-256 file. A successful run leaves both files in the release output directory.

Windows packages are unsigned. The macOS build uses local ad hoc signatures for nested binaries and the bundle, with [inside-out signing and recursive verification](https://developer.apple.com/library/archive/technotes/tn2206/_index.html). It does not use a Developer ID or notarization. OS download warnings may apply.

For matching-host builds on [GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), dispatch [the manual workflow](../.github/workflows/workbench.yml) from **Actions**. Choose **unix** for all four Linux and macOS targets. The standard matrix covers Windows x64, Linux x64 and macOS arm64. Intel macOS and Linux arm64 are selectable individually. The workflow retains successful ZIPs and checksums for seven days and has read-only repository permissions.

## Verify a build

The local tests need a graphical desktop or Xvfb. Set the two paths below for the platform you built. For macOS, use `Oxide Workbench.app/Contents/Resources/app` as the app path.

```sh
node --test compatibility/test/bridge.test.cjs compatibility/test/collectors.test.mjs
node compatibility/audit.mjs "$APP"
node compatibility/test.mjs "$BINARY"
node compatibility/gallery.mjs "$BINARY"
```

The audit verifies product settings, integrity hashes, application branding, icon data, notices, expected runtime modules and local path leakage. The offline suite installs and removes a VSIX and runs extension tests in a disposable profile. It also starts a second persistent test profile twice, including a launch with imported telemetry preferences. The optional gallery test is separate from the offline fixture.

See [the distribution notices](NOTICES.txt) for Code – OSS, Electron, Chromium, Material Icon Theme and Eclipse Open VSX licensing.
