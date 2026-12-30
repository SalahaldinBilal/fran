# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.5.8] - 2026-12-30

### Added

- History can show another branch or a tag without checking it out. Pick it in History's filters, or use "Show history" in its menu.

### Changed

- The push button shows in a repository without commits, disabled until the first commit.

### Fixed

- Fixed repository folders not deleting on Windows. The error now lists the programs using the folder.
- Fixed submodules staying on the old commit after a pull, merge, rebase or undo.

## [0.5.7] - 2026-12-22

### Fixed

- The branch list shows new and moved remote branches after a fetch, pull or push, also while it's open.
- Files whose line endings changed only on disk, like ones a build wrote again, no longer show in Changes with nothing to commit.
- Conflicted files can be discarded when your side had deleted them. Undo brings conflicts back as conflicts.
- A step's log in Actions loads by itself when the step finishes, instead of showing "Not Found". A running step with a long log shows what GitHub has of it so far.

## [0.5.6] - 2026-12-18

### Added

- An Actions view in the Git tab, from the menu after Changes and History. It lists the repository's workflow runs, filtered by workflow, branch, event and whether they're running or failed. A run shows its jobs as a graph you can drag and zoom, then each job's steps with their logs. Runs can be cancelled or run again, workflows started by hand with their inputs, and artifacts saved.

### Changed

- While a commit runs, the Commit button turns gray and says Committing, and how long it's been waiting shows under it with the last line your hooks printed. Amend and Add co-authors moved into the corner of the description box.
- Undo and Redo are now buttons in the Git tab's top bar instead of a row under the list. Their tooltips say what they take back.
- With nothing picked in Changes, the diff side shows the last commit, recent branches and where to open the repository, like it does with no changes.
- Dates and times follow your computer's own format, custom ones included, and change with it without a restart.

### Fixed

- Copying a commit's subject no longer takes a space from the author picture next to it.
- Files and commits in a submodule's changes have a right-click menu, and right-clicking no longer reloads the diff. Commits in a comparison have one too.
- Wrapped lines in diffs no longer leave a blank row after their indent, and their wrapped part lines up under it.
- Submodules follow `ignore` from `.gitmodules`, so one set to `dirty` no longer shows as changed for work inside it.
- Discarding a submodule also throws away the changes inside it and puts it back on its recorded commit, with a copy kept like for files. Undo brings both back. Before, Undo could remove the submodule's folder.
- Long branch names and other long text no longer push buttons, dialogs, menus and conflict choices past their edges. The text is cut short and shown whole on hover.

## [0.5.5] - 2026-12-13

### Added

- "Choose a branch to merge into" in the branch list opens a dialog where you pick a branch or tag and see how many commits it brings, which files will conflict and the diff of every file it changed. It can also squash, or rebase your branch onto the picked one. The branch menus' merge, squash and rebase open it too.
- Conflicts are easy to find in the changes list. A bar says how many files have one, with a Next button that goes to each of them and a switch that shows only those files. Folders say how many conflicts are inside, conflicted files are at the top of the list, and "3 files to resolve" in the merge bar can be clicked too.
- Commits with several authors show all of them, in History, comparisons, pull requests and submodules, and History's search finds co-authors. "Add co-authors" next to Amend puts people on your own commit, suggested from the repository's history and its people on GitHub.

### Changed

- A branch name can be typed with spaces and other characters git refuses. The dialog shows the name it will get, and says when a name is taken before anything is stashed or created.
- Applying a stash that was made on another branch asks first.
- The Commit button reacts right away. When a commit takes longer than 2 seconds it counts them, and the last line your hooks printed shows above it. The message can't be edited until the commit is done.
- The branch and fetch buttons keep their width while their text changes.
- "New branch" is next to the search in the branch list.
- A submodule's change lists its commits with their authors, and picking one shows only that commit's files. File names are no longer cut off by long folders, and clicking a commit id copies it.
- Opening a repository from Home while a tab only has one of its submodules open makes a new tab.
- With no local changes, Changes shows places to go next: the last commit, the branch's pull request and its checks, the newest stash made on it, recent branches, and your editor, terminal, file manager and the repository's page on GitHub. "Open a pull request" comes first for a pushed branch that has none.
- Long lines wrap in diffs. The button above a diff turns it off for all of them and is remembered, also in Settings > Git.

### Fixed

- Opening a pull request failed with an error from GitHub, and so did loading its review comments.
- With a submodule open, pull requests, branch rules, mentions, forking, publishing and the repository menu's GitHub items were the parent repository's. They are the submodule's own.
- Commits in a submodule are made as the account for its own remote, not the parent's.
- Deleting a tag in a submodule could also delete the parent's tag of that name with its next push, and the other way round.
- Forking from a worktree made the main folder's branch follow the fork. The branch you have open does.
- Forking from the repository menu didn't make the current branch push to your copy.
- Opening a submodule from its change didn't work for repositories on an SSH host.
- A new pull request starts with the repository's real default branch, not the first of main, master, develop or trunk.
- Starting a new pull request replaced the comparison open in History.
- Files of a comparison in History stopped opening after you looked at 8 other comparisons or stashes.
- Switching branch in a large repository read the list of changes over and over while git was still writing files. It's read once, when the switch is done.
- When the list of changes couldn't be read, it stayed out of date until something else changed. Fran tries again by itself, and a commit or switch that worked isn't reported as failed because of it.
- The spinner in blue buttons, like Commit, couldn't be seen.
- Dialogs with a text field, like New branch, didn't put the cursor in it.
- The error from a failed git hook showed color codes and ran its lines together.
- Changed words in a diff were marked against the wrong line when lines were added or removed between them. Each line is compared with its own older version, and lines with little in common aren't marked.
- A changed apostrophe, dash or other special character marked the whole word it was in.
- Swiping or fading between two versions of a transparent picture showed one through the other, and with pictures of different sizes the cut wasn't where the handle was.
- With all files in one scroll and wrapping on, some files weren't wrapped.
- In the branch list, the last branch pointed at stayed marked while the mouse was on the button below the list.

## [0.5.4] - 2026-12-09

### Changed

- New repository asks for a name and makes the folder in the "Clone into" folder (Fran in Documents when that's empty), instead of asking you to pick a folder.

## [0.5.3] - 2026-12-09

### Added

- Committing warns when a submodule has changes that aren't committed inside it, and can open that submodule.
- With one file or submodule checked, the summary can be left empty: the commit is called "Changed X" (or Added, Deleted, Renamed), shown as the summary's placeholder.
- Switching branch, creating one from another commit or checking out a commit puts submodules on the commit the new branch records. A submodule with changes inside it is left as it is.
- Right-clicking a misspelled word in the commit message, or any other field with spell checking, offers fixes and Add to dictionary.

### Changed

- Author profiles are gone. Commits are made as the repository's GitHub account, with its public email or else its private noreply address, unless the repository's own settings name an author. Each account can sign with one of your SSH keys, and keys of your own can sign as a backup or instead of the account's key, for some groups or every repository. Keys from your profiles move over.

### Fixed

- Discarding a submodule's change did nothing. It now checks out the commit the repository records for it. Changes inside a submodule stay, with a note to discard them in the submodule.
- A folder in the changes tree closes once nothing in it is changed, so new changes there don't open it again.
- Creating a tag with a name that's already taken shows the message in red, as an error.

## [0.5.2] - 2026-12-08

### Added

- "Undo commit" on the newest commit in History, like GitHub Desktop: the commit leaves the branch, its changes are back in Changes and its message in the commit box. A pushed commit asks first.
- Home's Repositories panel has a Recent section with the last opened repositories, like the repository picker.

### Changed

- New pull request works like GitHub Desktop's preview: pick the branch it goes into (searchable, with the default and recent branches first), see the commits and every changed file with its diff, then finish it on GitHub's own page.

### Fixed

- A submodule with only changes inside it can't be checked for the commit, since the commit can't take them. One that moved to a new commit and has changes inside shows partly checked, like GitHub Desktop, and so do the folders it's in.
- Creating a branch with changed files now asks whether to bring them or stash them, like switching does.
- The commit summary is spell checked, like the description.
- A changed submodule's "Update to the recorded commit" button is now "Check out" with the commit's id, and it's gone when the submodule only has work that isn't committed or commits that aren't on its remote. It asks before checking out, from its menus too.
- History marks the commits of a branch that isn't pushed yet as not pushed, the ones no remote branch has.
- Repositories in the picker's Recent section have the arrow that shows their worktrees and submodules.

## [0.5.1] - 2026-12-07

### Added

- A compact title bar, on by default: the buttons at the top right become one, showing counts like VPNs on or changes waiting. Turn it off in Settings > General.
- History marks the commits your next push will send.

### Changed

- Repository groups can be closed by clicking their title, in the repository picker, Home's Repositories panel and the Add repositories dialog.
- The pull and push counts only show on the push button now, and no longer make it wider when they appear.
- In the folder view of changes, folders start closed, opening one doesn't open the folders inside it, and each folder shows the added and removed lines of everything under it.
- Diffs only mark lines as added or removed. Moved lines aren't marked anymore.
- Opening a table that already has its tab open runs its query again, instead of only showing the tab.
- A tab bar with more tabs than fit fades at the edge where tabs are cut off, and a newly opened tab scrolls fully into view.
- The lock on private repositories is no longer colored.

### Fixed

- Using GitHub refresh tokens properly.

## [0.5.0] - 2026-12-06

### Added

- New: a Git client, with GitHub sign-in and pull requests. It works through your SSH hosts and VPNs, and your repositories sync to your clouds.

### Changed

- Code colors in the SQL editor, the value viewer and JSON views use VS Code's dark theme colors.

### Fixed

- Sync: an item edited here keeps the fields a newer Fran added to it. An item edited while only a newer Fran could read the cloud's copy keeps the edit after updating, where it didn't change the same part.

## [0.4.2] - 2026-12-01

### Fixed

- Syncing computers on different versions of Fran: an older one could delete settings and sync choices it doesn't know, or overwrite an item saved by a newer one. Items an older version couldn't read never arrived after it was updated.

## [0.4.1] - 2026-12-01

### Added

- Foreign key columns in query results have a link button in their cells, and Show row in the right-click menu, that shows the row the key points at. It opens in a popover, or a dialog if you pick that in Settings > Results.

### Changed

- Commit in a query tab shows the statements that changed something in the transaction, with their row counts, before it commits. Running a statement that commits on its own, like CREATE TABLE on MySQL, shows them too. Ctrl+click (Cmd+click on macOS) skips it.

### Fixed

- Closing a connection, or switching back to one, could freeze the window for a moment when its database has many tables.
- The tray menu had an empty gap under Open Fran.
- A VPN could keep counting users after everything using it was closed, so its tunnel never closed on its own.
- The Commit and Rollback buttons squeezed the running timer in a query tab's toolbar.

## [0.4.0] - 2026-11-23

### Added

- Delete table in a table's menu in the schema browser. It shows the DROP statement to review first, and closes the table's structure and designer tabs once it's gone.
- Ctrl+click (Cmd+click on macOS) skips the confirm for things that don't delete anything: closing tabs, Close others, quitting from the close button or the tray, disconnecting or turning a VPN on or off, signing out a device or a user, and running a query over unapplied grid changes. A middle click on a tab closes it without asking too.
- A VPN can be stopped while it's still connecting or turning on for the computer: Stop connecting on its card and menu, or its switch, the title bar menu and the tray. Stopping it no longer marks it as failed.

### Changed

- The review dialog for SQL changes only explains how a failure is handled when one could leave things half done, or when the change joins a transaction open in the tab. A single statement that applies fully or not at all gets no note.
- A VPN card shows why the VPN failed in place of its server, not just a Failed badge. It also shows what went wrong while OpenVPN is still retrying. Click it to open the log.
- A new version shows as a banner under the title bar on every page, with Install, Restart once it's installed, and What's new. Closing it hides it until Fran starts again.
- New app icon.
- Fran's interface now runs on Solid 2.

### Fixed

- A VPN server that turns a login down for now, like an Access Server with no free licenses, used to look like a timeout after 30 seconds. Fran now stops right away and shows the server's reason.
- Changing how many days of terminal logs to keep now updates the list of logs right away.
- The VPN editor could show the certificates of the profile opened before it.

## [0.3.1] - 2026-11-19

### Added

- A system notification when an agent is waiting for you to approve a change and Fran isn't the window in front. Turn it off in Settings > Agents.
- Read + write access for agents: changes run without asking you first. Fran shows a big warning and asks you to type the name before turning it on.
- Agent access per database. Expand a connection on the Access tab to see its databases, then hide each one or give it its own access level. Databases you don't set either follow the connection or stay hidden.
- Open transactions are shown. A query tab with one gets a TX flag, so does its connection's tab, and its toolbar offers Commit and Rollback. Messages that ran inside a transaction are marked. Closing the tab, disconnecting, switching databases or quitting asks first, since that rolls it back. Grid edits made while a transaction is open become part of it. If the server closes the connection, the tab says the transaction was rolled back.
- A log for each VPN, with what Fran did and what OpenVPN or WireGuard said. Open it from a VPN's menu, or by clicking its Failed badge.

### Fixed

- The SQL of agent calls on the Agents tab is colored like in the editor, in the connection's own dialect.
- A query tab whose connection dropped while a transaction was open used to reconnect and run the next statements outside it. It now says the transaction was rolled back and runs nothing.
- A Postgres connection ended by the server (`pg_terminate_backend`, a restart) failed one extra run before Fran reconnected.
- Running CREATE, ALTER or DROP DATABASE (or SCHEMA) in a query tab now refreshes the database list and the database picker.
- Table, view and other schema changes from a query tab now refresh the database they happened in, also when the name is qualified with another database or the statement starts with a comment.
- A VPN that dropped and got stuck reconnecting made every later connect through it fail until Fran was restarted.

## [0.3.0] - 2026-11-14

### Added

- Secrets: values with a name that any field can use. Add them on the Secrets page, then press the key button in a field to fill it from one, like a host, a port, a user or a database name. The field only saves the secret's name, and the value is read from the vault when you connect, so changing a secret changes it for everything that uses it. They work in database connections (inline SSH included), SSH hosts, identities, proxies, and a VPN's servers and user name.
- A password field can use a secret too, so several connections can share one password. The link button in the field picks one.
- A secret that has no value on this computer is asked for when you connect, and can be saved from that prompt.
- Secrets also work in file paths, SSL files, Kubernetes fields, WireGuard endpoints and SSH key passphrases.
- New: Sync. Keep your connections, SSH hosts, VPNs, snippets, saved queries, secrets and settings the same on every computer, end-to-end encrypted, with one cloud or several.
- New: Doppler support. Keep secrets in Doppler, and a password rotated there is picked up on the next connect.
- New: host your own sync server with Docker or NixOS, and manage its accounts, invites and limits from Fran.

## [0.2.0] - 2026-11-10

### Added

- Saved passwords can be shown again. Every password field has a Show button, and the Keychain tab, now called Secrets, lists every secret in the vault. Unlock its passwords once to see all of them for 5 minutes, with Copy on each. Your system confirms it's you first: Touch ID or your password on macOS, Windows Hello or your Windows password on Windows, and your desktop's password prompt on Linux. A shown password hides after 30 seconds, and a copied one is cleared from the clipboard after 30 seconds. If your account has no password, Fran doesn't ask, or asks for the app lock password when the lock is on.
- VPN profiles can be exported as an .ovpn with their keys inside, from the Secrets page, to use on another computer. Exporting an SSH key now asks your system to confirm it's you too.
- Slow queries, from the gauge button next to a connection's name. History lists the statements the server has seen from every client, not just Fran, grouped by shape with calls, total, mean and max time and rows, slowest on average first. It loads the top 200 by the column you sort by. When the server has more, changing the sort offers a reload to fetch the top 200 by the new column. Running now shows what's running at the moment and for how long, updated every 3 seconds. MySQL reads performance_schema, MariaDB reads it or the slow query log when performance_schema is off, Postgres reads pg_stat_statements and pg_stat_activity, and Cloudflare D1 reads the last 24 hours of query insights. When the server isn't collecting this or the login can't read it, the tab says what's missing and gives the SQL or setting to copy, and whether the server needs a restart. Fran never changes the server's settings itself. Click a statement to see all of it, copy it or open it in a query tab.
- Agents can read the slow query history with the new `slow_queries` tool, sorted by mean time unless they ask for total, max, calls or rows. They only see statements from the databases a connection shares with them.

- Results can be selected many rows or cells at a time. Click or drag across row numbers to pick rows, Shift+click for a range, Ctrl+click to add or remove one, drag across cells for a block, click a column header for the whole column, and Ctrl+A for everything. Shift+arrows extend the selection and Esc goes back to one cell.
- Ctrl+C copies the selection as tab-separated text that pastes into spreadsheets, and Ctrl+Shift+C adds the column names. The right-click menu also copies as CSV, JSON, a Markdown table or SQL INSERT statements. INSERT needs every column to come from one table.
- Delete row and Restore row work on every selected row at once.
- The connection editor fills itself in from a connection string. Paste one into the new Connection string field, or straight into Host. It reads `mysql://`, `mariadb://`, `postgres://`, `postgresql://` and their `jdbc:` and `+driver` forms, libpq `key=value` strings, and SQLite `sqlite:` and `file:` URLs or file paths, including SSL modes, certificate files, timeouts and sockets. A string for another database type switches the form to it. The password goes to the vault on save, and options Fran doesn't use are listed instead of dropped silently.
- Port forwards can listen on all networks (0.0.0.0) instead of only this computer, so WSL, containers and other machines can use them. It's a switch in the port forward dialog, off by default and saved with the connection.
- A welcome screen asks what you use Fran for, the database client, the SSH client or both, and shows where saved passwords are kept. Existing installs see it once, with the database client already picked.
- The Connections tab is now Home, a set of panels you can arrange: Databases (the connection cards, as before), SSH hosts, Recent (connections and hosts you opened lately), Port forwards and Snippets. Drag a panel by its header onto a side of another panel to dock it there, onto its middle to swap the two, or onto an edge of the page for a full-height or full-width panel. Drag the gaps to resize. The Panels menu shows or hides each panel and resets the layout, and the layout is remembered. Ctrl+F (⌘F on macOS) jumps to the search box, which filters every panel.
- Settings has a General page that turns the database client and the SSH client on or off. A part that's off is hidden everywhere: its tabs close, its settings pages go away, and turning off the database client hides the Agents button and stops the MCP server. Nothing saved is removed.
- Saved SSH hosts, in a new SSH hosts panel on Home. A host has an address, a login (an identity), jump hosts it's reached through and an optional SOCKS5 or HTTP proxy for the first hop. The editor shows the whole route. Home's New button adds a database connection or an SSH host.
- MySQL and Postgres connections can tunnel through a saved SSH host, with its jump hosts and proxy, instead of SSH details typed into the connection. "Save as an SSH host" turns a connection's own SSH settings into a saved host. Connections set up the old way keep working as they are.
- A Keychain tab, from the key button in the title bar. Keys: generate Ed25519, ECDSA or RSA keys into the vault, import keys by pasting them (straight into the vault) or from key files (copied into the vault or kept as files), copy the public key, and export a private key to a file with a new passphrase. Identities: a user and how it logs in, shared by every host that uses it. Proxies: SOCKS5 and HTTP CONNECT, with an optional login. Known hosts: every trusted server key, with search and forget.
- Import hosts from `~/.ssh/config`, from the SSH hosts panel or the welcome screen. `ProxyJump` becomes jump hosts and `IdentityFile` a key that keeps using the file. Patterns and `Match` blocks are skipped, hosts already saved aren't added twice, and the file is never written.
- Terminals. With the SSH client on, clicking a saved host opens a terminal tab through its route. Split right or down to get more shells on the same connection without logging in again, and drag panes around like Home's panels. A dropped connection says why, and Enter or Reconnect logs back in. The status bar shows the verified host key, the login and the keepalive. Terminal tabs aren't reopened on restart, the Recent panel lists the hosts you opened.
- Snippets, for commands you run often. Run sends one with Enter, Type it puts it at the prompt without pressing Enter, and snippets marked "Ask first" confirm before running. They're in a drawer in every terminal and in a Snippets panel on Home. A host can type one at the prompt after login.
- Saved port forwards through SSH hosts: local, remote (the server listens and sends connections back to this computer) and dynamic (a SOCKS5 proxy). Start and stop them from the new Port forwards panel, a host's menu or a terminal's top bar. Local and dynamic forwards listen on 127.0.0.1 unless you turn on all networks. Running forwards stop when Fran closes.
- Login password in the snippets drawer, for sudo prompts. It types the host login's saved password at the prompt without pressing Enter. The password goes from the vault to the server and never passes through the window.
- A Terminal page in Settings for the font, size, cursor, scrollback and copy on select.
- Terminal safety, on by default. Pasting text with line breaks shows what will run and waits for a click, and bracketed paste markers are stripped from the clipboard text. Links open in your browser only after a confirm, and only `http` and `https` ones. A server can write to the clipboard (OSC 52, for tmux and vim) only if that host allows it, and can never read it. Scrollback stays in memory.
- Agent forwarding per host, off by default, with a warning in the host editor and the terminal's status bar while it's on.
- Files over SFTP. Open them from a terminal's Files button, or a host's card or menu. This computer is on the left and the server on the right. Drag files between the two, onto a folder to put them there, or use Upload and Download. Rename, delete, new folder, permissions and copy path are in the right-click menu, and server files up to 1 MiB can be previewed as text. When a terminal to the host is open, its connection is reused, so there's no second login.
- A transfer queue under the file panes with progress, speed, cancel and try again. Folders copy with everything in them, and up to 3 transfers run at once per server. When a file is already there it asks whether to overwrite, skip or keep both, optionally for the rest of the transfer. An overwrite writes the new copy next to the old file and only swaps it in once it's complete. Cancelling deletes the half-copied file, closing the tab with transfers running asks first, and a dropped connection shows right away.
- Drop files from Explorer or Finder onto the server pane to upload them. Columns sort by name, size or modified, with folders kept on top. On Windows a Drives button switches the local pane to another drive.
- App lock, in Settings > Security. With a password set, the vault key is no longer kept in the OS keychain: it's wrapped with a key derived from the password (Argon2id, 64 MiB, 3 passes), so saved passwords and keys can only be read after you unlock. Fran locks when it starts and after 5, 15 or 60 minutes idle, or from the lock button in the title bar. Terminals, sessions and port forwards keep running while it's locked, and agent changes waiting for approval don't time out behind the lock screen. If you forget the password, the lock screen can reset the vault.
- Terminal logs, off by default, in Settings > Terminal. What terminals print is saved encrypted, one file per day, and kept 7, 30, 90 or 365 days. What you type is never saved. Saved logs can be read from the same page, as plain text, or deleted.
- Search on Home lists matching connections, SSH hosts, port forwards and snippets as you type. Arrow keys pick one and Enter opens it.
- SSH hosts can be put in order and moved between groups by dragging, and groups can be added, renamed and removed, the same way as connections.
- File transfer safety. Names from the server that would land outside the chosen folder, like `../evil` or ones with slashes, a drive letter or a reserved Windows name, are skipped with the reason shown in the queue. Links inside folders aren't followed. Downloads never keep setuid, setgid or the executable bit. Deleting a folder says how many files go before it runs.
- A VPN client, turned on in Settings > General or on the welcome screen. Import an OpenVPN profile (.ovpn) or set one up by hand in the new VPN panel on Home, which shows VPNs as cards like SSH hosts, or as one-line rows in its compact view, and sits under Recent in the default layout and is added to your own layout when you turn the VPN client on. A login in the profile, inline or in a file next to it, is imported too: the user name goes in the profile, and the password goes to the vault with the client and TLS keys. Scripts, plugins and compression in a profile are left out, and the editor lists what was used, left out and not needed.
- MySQL and Postgres connections, and SSH hosts, can go through a VPN. Fran opens its own tunnel when you connect, with OpenVPN 3 running in a separate process and a network stack of its own, so it needs no admin rights and nothing else on the computer uses the VPN. Everything using one VPN shares its tunnel, and it closes 30 seconds after the last one is done. A one-time code is asked for on each connect and never saved.
- A VPN can be turned on for the whole computer, with the switch on its row in the VPN panel or from the shield in the title bar, which turns green while one is on. Fran runs the installed OpenVPN 2.6 or newer for it: through OpenVPN's Interactive Service on Windows, where your account has to be an administrator or in the "OpenVPN Administrators" group, and after your admin password on macOS and Linux. The client key stays in Fran, which signs for OpenVPN, and the login goes over OpenVPN's management connection, never to a file. OpenVPN connects to Fran, which checks it's the OpenVPN it started before saying anything, and OpenVPN stops by itself if Fran closes or crashes. While it's on, Fran's own connections through that VPN can only leave through its adapter, look names up with the VPN's own DNS servers, and work over IPv6 too. Connections and terminals using the VPN move over by themselves, and back to Fran's own tunnel when you turn it off. The confirm lists what's using it. A new one-time code, a wrong password or a second sign-in step from the server is asked for in the window while it stays on. Profiles marked "Needs system mode", like ones with legacy ciphers, a TAP adapter, or an HTTP or SOCKS proxy, work this way, and so does a legacy fallback cipher. Ed25519 client keys work both ways. The VPN editor has two settings for it: send all traffic through the VPN, and use the VPN's DNS. Turning off the VPN client turns these VPNs off too.
- Settings > VPN, with the OpenVPN program and its version, how long an own tunnel stays open after its last connection (30 seconds, 2 or 10 minutes), and how long a connect waits for a VPN. On Windows it shows the program the Interactive Service runs and whether your sign-in may start it with Fran's settings.
- Open now lists running VPNs with Disconnect, or Turn off for ones on for the computer.
- VPNs can be put in order and moved between groups by dragging, and groups can be added, renamed and removed, the same way as SSH hosts.
- Fran keeps running in the tray when you close the window, so VPNs, port forwards, terminals and the MCP server keep going. It's on by default, and can be turned off in Settings > General. The tray menu opens Fran, turns each VPN on or off for the computer, stops running port forwards and locks the app. The icon gets a green dot while a VPN is on for the computer. Quitting asks first when something is running, for example "2 VPNs, 1 port forward and 3 terminals stop". The first time the window goes to the tray, a notification says Fran is still running. On macOS the Dock icon goes away while the window is hidden. On a desktop without a tray, closing the window asks the same before quitting.
- Profiles that keep their key elsewhere work too. A PKCS#12 file is read on import after asking for its password, and its key goes to the vault like any other, so it works both ways. A key in the Windows certificate store is used by OpenVPN while the VPN is on for the computer. A smartcard works while it's on for the computer once you choose its PKCS#11 library in the VPN's settings, and its PIN is asked for in the window. Fran never takes that library from the file, since it runs inside OpenVPN as admin. Static key profiles are left out with the reason: they'd need the key in a file on disk, and OpenVPN 2.7 removed that mode.
- After turning a VPN off for the computer, one that asks for a one-time code asks for a new one, so what was using it moves back to Fran's own tunnel right away.
- Fran's own VPN service, on Windows, macOS and Linux, turns VPNs on for the whole computer without the installed OpenVPN and without asking for the admin password each time. Set it up once in Settings > VPN or on the welcome screen, which asks for admin rights once. Choose who may use it: everyone signed in at this computer, or only you and administrators. It sets the computer's address, routes and DNS from what the server pushes, keeps the VPN server itself outside the tunnel, and removes all of it when the VPN goes off, when Fran closes and after a crash. An OpenVPN client key stays in Fran. A WireGuard key is handed to the service while the VPN is on, since WireGuard has no way to keep it out, and is never written to disk there. Update and Remove are on the same page, and uninstalling Fran removes it too. On NixOS it's turned on with `programs.fran.vpnService`.
- VPNs turn on for this computer through Fran's VPN service. Turning one on before the service is set up offers to set it up. Settings > VPN can send OpenVPN profiles to the installed OpenVPN instead. Profiles Fran's engine can't run, like TAP, legacy ciphers and proxies, use the installed OpenVPN either way, and say "Needs the installed OpenVPN". On Windows an Install OpenVPN button runs winget, on macOS it runs Homebrew, and on Linux the command for your distribution is shown to copy.
- WireGuard profiles, as an own tunnel or on for the whole computer through Fran's VPN service. Import a wg-quick .conf or fill one in, with the private key pasted or generated in Fran and kept in the vault. Only its public key is shown, to give to the server. Scripts in the file never run. A file with more than one peer is refused, since a VPN in Fran is one peer. Export writes a standard .conf with the keys inside, after your system confirms it's you.
- While a database, terminal or file browser waits for its VPN to connect, it says so. The time the VPN takes no longer counts toward the SSH connect timeout.

### Changed

- Fran DB is now called Fran. It installs as a new app, and on its first start it copies your connections, saved passwords, settings, saved queries, open tabs and agent history from Fran DB. Fran DB itself is left as it was, so you can uninstall it once Fran has everything. On NixOS the flake's package and the input in the examples are now `fran`.
- The prompt for a new SSH host key shows where to check the fingerprint on the server, which hop of a longer route it's for, and whether OpenSSH on this computer already trusts the key.
- A changed SSH host key can no longer be accepted with one click. The warning shows the old and new fingerprints and only replaces the trusted key after you type the host name.
- SSH connections no longer offer SHA-1 key exchange, `ssh-rsa` SHA-1 signatures, DSA or CBC ciphers.
- SSH connections refuse every channel a server tries to open unless Fran asked for it, such as X11, agent or forwarded port channels.
- Home is tighter, with less space between and inside panels, and its default layout has three panels: Databases and SSH hosts on the left, Recent on the right. Port forwards and Snippets are in the Panels menu. A layout you arranged yourself stays as it is.
- SSH hosts show as cards, like database connections, with the login, a Browse files button and Open terminal. The button in the panel header switches to a compact one-line view.
- Database cards and the rows in Home's panels share the same icon tiles and badges, and host rows get the color fill too when it's on.

## [0.1.5] - 2026-11-01

### Added

- MySQL and Postgres connections can reach a database in a Kubernetes cluster through `kubectl port-forward`. The connection form lists the contexts in your kubeconfig and always uses the one you pick, whatever kubectl's current context is.
- Connections can be put in groups. The connection editor has a Group field that suggests existing groups, and the Connections tab shows a section per group. Edit groups on the Connections tab adds, renames and removes groups, and shows handles for reordering groups and connections by dragging. Dragging a connection into another group moves it there.

## [0.1.4] - 2026-10-27

### Added

- Query tabs have a Format button (Shift+Alt+F) that tidies up the SQL, or only the selected part, in the connection's dialect. Settings > Formatting sets the letter case of keywords, functions and data types, the indent, where AND and OR go, how long an expression stays on one line and the blank lines between statements, with a live preview.
- Settings > Results has a default row limit that new query tabs start with. Changing the limit in a tab only affects that tab, and each tab remembers its own.

### Changed

- Settings open in their own tab instead of a dialog.
- The row limit now stops the server from sending more rows than the limit, for every query, not only the ones Fran DB writes. Before, the whole result was sent and the extra rows thrown away, which made big tables slow to open.
- Agent queries now time out after 60 seconds instead of 30, and the timeout can be changed on the Agents tab's Server page.
- Query table puts the row limit in the SELECT itself. Changing the tab's limit updates the LIMIT too, as long as you haven't edited the query.

### Fixed

- "No limit" returned no rows on SQLite and Cloudflare D1.

## [0.1.3] - 2026-10-26

### Added

- Each database (or schema on PostgreSQL) shows its total size next to its name in the tree.
- Query results that can be edited have an Add row button, including results from an empty table.
- Query results from Cloudflare D1 can be edited when the query reads one table and lists its columns by name or with `*`.
- Connection tabs and the tabs inside a database can be reordered by dragging them.
- Coding agents like Claude Code, Cursor and VS Code can use your connections through an MCP server built into Fran DB. The robot button in the title bar opens the Agents tab, where you turn the server on and copy the JSON to add it to an agent. Its Access page sets what agents may do with each connection: nothing (the default), read, or read and ask before changing anything, optionally limited to some databases. Agents get tools to explore the schema and read rows, so they rarely need their own SQL. Every change they want to make opens a review in Fran DB showing each row's current and new values, the SQL and the agent's request, and only runs after you approve it. The Activity page lists open and closed agent sessions and every call with the SQL it ran and what the agent got back, kept encrypted and browsable by day. The Server page has switches to turn off raw SQL or changes for every agent and to stop keeping history.

### Changed

- When you run several statements, each one shows up in Messages, and its results in their own tab, as soon as it finishes instead of all at the end. Messages stays in front while they come in.
- Tinting the whole tab and connection card with the connection's color is now one switch in Settings > Appearance, on by default, instead of a setting on each connection.
- The separate table data view is gone. Double-clicking a table, or Query table in its menu, opens a query tab with a SELECT for it and runs it. If that table already has a tab whose SELECT you haven't changed, that tab comes to the front instead. Settings > Results has a switch to open the SELECT without running it.

## [0.1.2] - 2026-10-25

### Added

- Port forwarding for SSH tunnel connections. The cable button on a connection card, or in the schema browser header once connected, opens a dialog where you pick a local port. While the forward runs, other programs on your machine reach the database at `127.0.0.1:<port>` through the tunnel, with or without a session open. Stop it from the same dialog. The port you used last is remembered per connection, but a forward never starts on its own.
- SQLite databases. Open a database file, optionally read only, browse and edit its tables, and run queries. Attached databases show in the tree next to `main`. Foreign keys are enforced by default, and you can turn that off per connection. When a change fails because an index or trigger calls a function that only the app that created the database has, the error names that index or trigger and explains why.
- Cloudflare D1 databases, through Cloudflare's API with an account ID and an API token. Browse, query and edit them like SQLite, and switch to the account's other D1 databases without reconnecting. D1 doesn't allow BEGIN and COMMIT, so saved edits are sent as one batch that applies all together or not at all.
- The table designer works with SQLite tables. It can rename tables and columns, add and drop columns, and change indexes. SQLite can't change a column's type, NULL setting or default in place, so the designer tells you when a change would mean rebuilding the table.
- Connections can use a custom color, picked with the eyedropper swatch after the presets.
- A connection's color can tint its whole tab and connection card instead of just the dot and icon.

## [0.1.1] - 2026-10-24

### Added

- SSH tunnels can log in with your SSH agent. It uses `SSH_AUTH_SOCK` on macOS and Linux, and the OpenSSH agent or Pageant on Windows. Agents with their own socket, like 1Password, can be set per connection.
- Nix flake with a dev shell and a Linux package. Nix installs say when an update is out but leave installing it to Nix.

### Changed

- The tabs now sit in the window's title bar, with the window buttons next to them. There's always some empty space before the buttons for dragging the window, and double-clicking it maximizes. On macOS the usual window buttons stay where they are.
- Opening Fran DB while it's already running brings the open window to the front instead of starting a second copy.

### Fixed

- The app no longer opens to a blank white window while it starts. A small loading window shows instead, and the app replaces it once it's ready. You can drag the loading window around, and closing it quits the app.

## [0.1.0] - 2026-10-23

- Initial release
