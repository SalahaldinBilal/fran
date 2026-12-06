# Fran

A desktop app for databases, SSH, VPNs and git: MySQL, MariaDB, PostgreSQL, SQLite and Cloudflare D1, SSH terminals and file transfers, OpenVPN and WireGuard, and a git client with GitHub pull requests. Built with [Tauri 2](https://tauri.app/) and [SolidJS](https://www.solidjs.com/).

## Download

| Platform | Download |
| --- | --- |
| Windows (x64) | [Installer](https://frandb.won.fyi/fran_latest_x64-setup.exe) |
| macOS (Apple Silicon and Intel) | [Disk image](https://frandb.won.fyi/fran_latest_universal.dmg) |
| Linux (x64) | [AppImage](https://frandb.won.fyi/fran_latest_amd64.AppImage) |

Older versions are on the [releases page](../../releases). The app checks for updates when it starts, and Settings > Updates installs them.

The macOS build isn't signed, so macOS blocks it the first time. Open System Settings > Privacy & Security and click Open Anyway. On Linux, make the AppImage executable with `chmod +x` before running it.

### NixOS

Add the flake to your system flake's inputs. The `stable` branch always points at the latest release:

```nix
inputs.fran = {
  url = "github:SalahaldinBilal/fran/stable";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

To stay on one version, use its tag instead, like `github:SalahaldinBilal/fran/v0.1.1`.

Then add the package to your configuration, with `inputs` passed in through `specialArgs`:

```nix
environment.systemPackages = [
  inputs.fran.packages.${pkgs.stdenv.hostPlatform.system}.default
];
```

Rebuild with `nixos-rebuild switch`. To update, run `nix flake update fran` and rebuild. The app tells you when a new version is out.

Every release is built for x86_64 and aarch64 Linux and pushed to a binary cache. Add it so Nix downloads the build instead of compiling it:

```nix
nix.settings = {
  extra-substituters = ["https://cache.kirsi.dev"];
  extra-trusted-public-keys = ["cache.kirsi.dev-1:kobyAUhAcq9OMNdNJCX6R0zz5GZ7OGv8SP7uJxcH8Cw="];
};
```

## Features

**Connections**
- TCP, a Unix socket, a Windows named pipe (MySQL only), or TCP through an SSH tunnel with a password, a key file or your SSH agent
- SQLite files, and Cloudflare D1 through Cloudflare's API
- SSL modes from "if available" up to full certificate and host name checks
- SSH host keys are checked against the ones you've trusted before, and a new or changed key asks first
- Port forwarding through an SSH tunnel
- Passwords and key passphrases are kept in an encrypted file whose key lives in the OS keychain
- On PostgreSQL, switch to another database in the same connection without logging in again

**Queries**
- SQL editor with completion from the connected schema, and warnings for unknown tables and columns
- Run the statement under the cursor or the whole script, and cancel a query while it runs
- Each query tab has its own connection, so session variables and transactions stay in that tab
- Saved queries, and open tabs come back the next time you connect

**Data**
- Double-click a table to open a SELECT for it in a query tab
- Filter query results, and edit them when they come from a single table with its primary key
- Edit cells in place or in a viewer made for dates, numbers, JSON, binary and ENUM/SET values
- Every change shows the SQL it will run first, and row edits run in one transaction

**Structure**
- Table structure, DDL and ready-made SELECT, INSERT, UPDATE and DELETE statements
- Table designer for columns, indexes and foreign keys that writes the ALTER TABLE for you to review

**Agents**
- A built-in MCP server lets coding agents like Claude Code and Cursor use the connections you share with them, read only or asking you to approve every change. It's off by default, and no connection is shared until you choose to

**SSH**
- Saved hosts with jump hosts and a SOCKS5 or HTTP proxy, or imported from `~/.ssh/config`
- Terminals in tabs, split into more shells on the same connection without logging in again
- Files over SFTP, side by side with this computer, with drag and drop and a transfer queue
- Local, remote and dynamic port forwards, and snippets for commands you run often
- Keys generated or imported into the vault, shared logins, and every trusted host key in one place

**VPN**
- OpenVPN profiles (.ovpn) and WireGuard configs (.conf), imported or set up by hand
- Connections and SSH hosts that use a VPN get their own tunnel inside Fran, with no admin rights, and nothing else on the computer uses it
- A VPN can also be turned on for the whole computer through Fran's VPN service, set up once with admin rights

**Git**
- Repositories in tabs: pick the files or lines that go into a commit, then fetch, pull and push
- Branches, tags, stashes, worktrees and submodules, history with a commit graph, blame and compare
- Merge, rebase and cherry-pick, conflicts solved in the diff, and Undo for most changes
- Sign in to GitHub to clone, publish, fork and review pull requests
- Remotes on your saved SSH hosts and VPNs connect through them, and repositories in WSL or on an SSH host work like local ones
- Needs git 2.41 or newer installed

**Secrets**
- Named values any field can use, like a host, a user or a password, so one change updates every connection that uses it
- Values can live in Doppler, and a password rotated there is picked up on the next connect

**Sync**
- Keeps connections, SSH hosts, VPNs, repositories, GitHub accounts, snippets, saved queries, secrets and settings the same on every computer
- End-to-end encrypted, so the server only stores data it can't read. Passwords and keys only sync if you turn them on
- One cloud or several, like a personal one and a work one, with a choice per kind of item, per group or per item
- The sync server can be self-hosted with Docker or on NixOS, see [server/README.md](server/README.md)

## Your data

Everything is stored in the app data folder:

- Windows: `%APPDATA%\com.fran.app`
- macOS: `~/Library/Application Support/com.fran.app`
- Linux: `~/.local/share/com.fran.app`

Connection profiles, SSH hosts, VPN profiles, repositories, GitHub accounts, saved queries, secret names, sync state, open tabs and settings are JSON files there. Passwords, keys, GitHub tokens and secret values only go in `secrets.vault`, which can't be read without the key in the OS keychain.

Fran used to be called Fran DB, which kept its data in `com.frandb.app`. On its first start Fran copies that folder and the vault key, and leaves Fran DB's own copy alone.

## Development

Needs Node 24 and a stable Rust toolchain, plus [Tauri's system dependencies](https://tauri.app/start/prerequisites/) for your OS. With Nix, `nix develop` gives a shell with all of them.

```sh
npm install
npm run tauri dev
```

This starts the Vite dev server and the Rust backend together. `npm run dev` runs the frontend alone, without the Tauri APIs.

After changing `app-icon.svg`, regenerate the icons with `npm run tauri icon app-icon.svg`.

### Tests

Inside `src-tauri/`:

```sh
cargo test                              # unit tests
cargo test --features e2e --test e2e    # end-to-end tests against real databases
```

The end-to-end tests start MySQL and PostgreSQL in Docker, run every test against each, and remove the containers afterwards. Add a filter to run part of them, like `-- postgres_17`.

The git client's engine has its own tests, which run real git in temporary folders: `cargo test -p git-engine`, with git 2.41 or newer installed.

The sync server isn't part of the Cargo workspace, so its tests run from `server/` with `cargo test`. Build it there first and the app's sync tests use it too. Without it they print "skipped".

On Windows without Docker Desktop, Docker can run inside WSL instead. Have dockerd also listen on `tcp://127.0.0.1:2375` and set `DOCKER_HOST=tcp://127.0.0.1:2375`. The tests start the WSL distro if it isn't running. To use a database you already have instead of a container, set `FRAN_E2E_<SERVER_ID>=host:port:user:password`, for example `FRAN_E2E_POSTGRES_17`.

### Releasing

1. Add the user-facing changes under `## [Unreleased]` in `CHANGELOG.md`.
2. Run `npm run version:bump <version>`, which sets the app's version and dates the changelog section.
3. Commit, tag `v<version>` and push the tag.

The release workflow builds all three platforms, uploads the installers, publishes the GitHub release, and points the in-app updater at the new version.
