# herdr-gpui

A desktop window for a herdr server. The sidebar switches between two
layers:

- **Spaces** lists each space with its agents under it, most urgent first.
  Click a space or an agent to focus it.
- **Files** shows the files of the space you are in. The row at the top
  names that space, drawn like its row in the space list; click it to pick
  another space. The `Spaces` switch counts blocked agents in other spaces.

Files open as documents in the main area, beside the terminals of the space,
so an agent's edit can be read next to the agent. Documents are edited in
place and saved with `Ctrl+S`; the server refuses a save when the file
changed on disk since it was read, so an agent's edit is never overwritten.
Content search (`Ctrl+Shift+F`) lists matches in the main area; type a
replacement above them and `Preview` shows each changed line before `Apply`
writes them all, refusing any file edited since it was read, and
`Undo replace` puts the files back. Files and folders dropped on the files
layer are sent into the folder they are dropped on, or the selected folder,
on the server's host or in the space's ssh host or container; names already
there ask whether to keep both or replace. Changed
files are coloured in the tree from `git status`, and a folder that holds a
change is marked even while closed; `diff` (or `Ctrl+Shift+D`) shows a
document's changes against `HEAD`. Images, and Markdown through `preview`
in a document's header, open in their own preview tab beside the document;
the Markdown preview follows unsaved edits. Images are read with
`file.read_bytes`, or through the space's pane with `pane.download.*` on
servers without it and in ssh and container spaces. Open documents,
the tree and its Git state are read again every two seconds, so an agent's
edit shows without asking; a document with unsaved edits keeps them and is
marked as changed on disk instead.

## Running

```sh
herdr-gpui                              # this machine (on Windows: the default WSL distribution)
herdr-gpui --target wsl:Ubuntu          # a WSL distribution, through wsl.exe
herdr-gpui --target devbox              # an ssh destination
herdr-gpui --session work --layer files --open src/main.rs --search TODO
herdr-gpui --diff src/main.rs             # open with a file's changes shown
herdr-gpui --search TODO --replace DONE   # preview a replacement
herdr-gpui --upload ./report.pdf          # send a file into the space's root
herdr-gpui --machine devbox --machine wsl:Ubuntu#work   # more machines beside this one
```

Besides the target, the window connects to each `--machine`
(`<target>` or `<target>#<session>`) and to the ssh machines the TUI has
saved, unless `--no-saved-machines`. The Spaces layer then lists each
machine with its spaces and agents under it; clicking a machine, or a space
or agent of one, shows that machine's files and terminals. Only the shown
machine streams its terminals; the others keep their lists current. A
machine is not switched to while a document has unsaved edits, so they are
never saved to the wrong one. The palette lists every machine's agents.
`▾` beside a machine or a space folds it, hiding its spaces or agents.
A machine that cannot be reached or drops its connection is tried again
after 2, 4, 8, 16 and then every 30 seconds, and its row says why it failed
(for ssh, the last line ssh printed); clicking it tries at once.

The window starts `herdr remote-client-bridge` on the target and speaks the
stable client endpoint protocol over its stdio, so the target needs a herdr
that supports endpoint generation 1. `--herdr <program>` (or
`HERDR_GPUI_HERDR`) names the local `herdr` program.

| Key | Action |
| --- | --- |
| `Ctrl+Shift+P` | Command palette: every action below, every agent most urgent first, and every space |
| `Ctrl+Shift+E` | Switch between Spaces and Files |
| `Ctrl+Shift+F` | Search the files of the current space |
| `Ctrl+S` | Save the shown document |
| `Ctrl+Shift+W` | Close the shown document or search |
| `Ctrl+Shift+R` | List the files again |
| `Ctrl+Shift+T` | New terminal tab in the current space (also `+` in the tab bar) |
| `Ctrl+Shift+L` / `Ctrl+Shift+J` | Split the focused pane right / down; the new pane, like a new tab, opens where the focused pane runs (its folder, ssh host or container) |
| `Ctrl+Shift+X` twice | Close the focused pane (the first press asks) |
| `Ctrl+Shift+N` | New space where the current one starts new spaces (also `+ New space`) |
| `Ctrl+Shift+D` | Switch the shown document between its text and its changes against `HEAD` |
| `↑` `↓` `←` `→` `Enter` | Walk the sidebar |
| `Ctrl+Shift+Z` | Zoom the focused pane over its tab, or back |
| `Ctrl+Alt+←→↑↓` | Focus the pane beside the focused one |
| `Ctrl+Alt+Shift+←→↑↓` | Grow the focused pane toward that side |
| `F1` | Every action and its key |
| `Ctrl+Shift+G` | Go to an agent of any machine, with its last request and result or its recent output |
| `Ctrl+Shift+C` | Copy the text selected in a terminal |
| `Ctrl+Shift+V` | Paste into the terminal |

`Ctrl+S` works while a document has focus. The tab and pane chords
(`Ctrl+Shift+T`, `L`, `J`, `X`) work while a terminal has focus, and the
others work anywhere outside a text field, so typing in the search or a
document never triggers them.

`Editor` in the files toolbar opens the selected file in `$EDITOR` over the
space's terminal, on the host or in its ssh host or container, and
`↗ editor` beside a match opens it at that line.

Double-clicking a word in a terminal selects it. Holding `Ctrl` over a link
underlines all of it, and `Ctrl`-clicking opens it. The palette also swaps
panes, moves tabs and spaces, renames a pane, opens a pane's scrollback in
the editor, sets who gets right clicks, finds text in a pane (`Find text in
the focused pane`, then `Find the previous match`), jumps to the previous or
next shell prompt and selects a command's output (each from the selection,
so a second jump goes on from the first), clears a pane, reloads the
server's configuration, and lists agent integrations to install. `Go to a
file by name` turns the palette into a list of the space's files from Git's
index: type parts of a path and pick one to open it. Custom commands of the
server's configuration run from the palette and, while a terminal has
focus, from their keys: a key without the prefix at once, and one behind it
after the server's prefix key (`prefix` shows in the status line while the
next key is awaited; the prefix twice sends it to the program). Without a
custom command behind the prefix, the prefix key stays the program's. The
server's announcements and release notes show as a card until closed.
Notifications show in the top right corner for a while; clicking one about
a pane shows it. While the window is behind others they also go to the
desktop's notifications (`notify-send` on Linux, a toast on Windows, which
registers the `Herdr.Desktop` app name under the user's registry classes the
first time) and the window asks for attention. A bell tints the terminal for a moment, text a program
copies with OSC 52 reaches the clipboard, the shown pane's title names the
window, and the server's tab bar status shows at the right of the tabs.

Images programs draw with the Kitty graphics protocol show over their
cells in the terminal.

Under the files, a band shows the selected path as the server reports it:
its size or entry count, modification time (in UTC), permissions and owner,
a link's target, and its Git state.

Right click a pane (where its program does not take the mouse, or with
`Shift`), a file or a space for its menu; a file's or folder's menu can
download it into this computer's `Downloads` folder, under a free name; `≡` in the status line opens the
main menu, and `+ New space` asks where the space runs: here, in a worktree
of the shown space, in a container, or on an ssh host. Cards list worktrees
to open, create or remove, previews to open in the browser or stop, assisting
agents to ask about a pane, ssh hosts and containers to open spaces in, and
the window's settings: light or dark, where notifications show, and what a
bell does. The settings are kept in `herdr-gpui/settings.json` under the
user's configuration folder. A first-run card explains the layout once.

Dragging in a terminal selects its text, unless the program there takes
the mouse; hold `Shift` to select over such a program. Drag the line between
two panes to resize them. Double-click a terminal tab to rename it; the `×`
on the shown tab closes it on a second click within two seconds. Pointing at
a space shows `✎` to rename it and `×` to close it, which also asks for a
second click, since closing ends its terminals.

While the server shows the agent view, the Spaces layer lists its agents in
the view's order under the view's name instead of grouping them by space.

Typing in the terminal goes through the window's input method handler, so
an IME's composition is drawn at the cursor and its committed text is sent
to the pane; this has not yet been tried with a real IME.

Files of an ssh or container space are listed, read and saved through that
pane (`pane.file.write`, which also refuses a file changed since it was
read), dropped files are uploaded and images read through it; search,
replace, Git state and file operations are offered for spaces on the
server's host.

## Building

The crate is a workspace member but not a default member, so the herdr build
and CI do not need GPUI's system libraries.

```sh
cargo build -p herdr-gpui --release
```

On Linux, GPUI needs the development files of xkbcommon, wayland, x11/xcb,
fontconfig and freetype (Debian/Ubuntu: `libxkbcommon-dev libxkbcommon-x11-dev
libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev`).
On Windows it builds with the MSVC toolchain and the Zig version herdr's
`ghostty-vt` needs. The window has no console; the bridge process it starts
runs without one either, and `--help` and argument errors print nowhere.

From Linux, `cargo check --target x86_64-pc-windows-msvc` works with the SDK
from `scripts/windows_cross.py setup` once the C compiler, librarian and
resource compiler point at Zig: `CC_x86_64_pc_windows_msvc` running
`zig cc -target x86_64-windows-msvc` (with `ZIG_LIBC` set to the SDK's
`libc.txt` and cc's own `--target=` dropped), `AR_x86_64_pc_windows_msvc`
running `zig lib`, and an `llvm-rc` on `PATH` running `zig rc` without the
`/no-preprocess` flag, with `CFLAGS_x86_64_pc_windows_msvc=-fno-sanitize=undefined`
because Zig's debug C builds call the UBSan runtime. Linking also works:
set `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld` and pass the SDK's
`crt/lib/x86_64`, `sdk/lib/um/x86_64` and `sdk/lib/ucrt/x86_64` with
`-Lnative` in `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS`. Build with
`--release`: a debug build asks Direct3D for its debug layer, which a
Windows without the Graphics Tools feature refuses. The release build needs
GPUI's shaders compiled by the Windows SDK's `fxc.exe` into
`shaders_bytes.rs` in the `gpui-pre-windows` build directory, which its
build script does only on a Windows host; from WSL, `fxc.exe` runs through
interop.

## Not yet

- The Windows build has been cross-built from WSL and run on Windows against
  the WSL server, and files dropped from Explorer upload there; typing
  through a Japanese IME, selecting or dragging splits with a real mouse,
  and the image preview tab have not been tried there.
- Clicking a Windows toast does nothing: the TUI's click handler needs the
  bundled ConPTY host beside the executable. The toast on Linux and macOS
  likewise only tells.
- Sounds: the window has no audio, so a bell tints the terminal instead.
- Search, replace, Git state and file operations in ssh and
  container spaces, which the TUI does not offer there either (uploads and
  saves work there).
