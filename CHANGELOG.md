# Changelog

All notable changes to ssm-tui are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.2] - 2026-12-25

### Added

- **History view (`H`):** every version of a parameter or a secret, with the changes between versions, a chart of the changes, and details that say who changed a version and when.
- **Find in the history (`/`):** show only the versions that changed a text, for example one key.
- **Restore (`R`):** save an older version again as a new version, after a review.
- **Review before every change:** before an existing value is changed, and before a parameter is added, a box shows the lines you add and remove, the size against the limit, and warnings for JSON that is not valid, lines that are not `KEY=VALUE`, and keys set twice. Nothing is saved before `Enter`. A new secret and a duplicate in this account are created at once: they never overwrite anything.
- **Conflict box:** when a colleague saved the same item while you were editing, you see their change and yours, and choose to merge, overwrite, edit again or discard. Their change is never overwritten without asking.
- **Compare (`C`):** compare an item with another one key by key, in the same account or in another account through another AWS profile. A twin that does not exist can be created as a copy.
- **Promote:** tick keys in the compare view and put them into the other item (`p`), or replace its whole value (`P`). `x` turns the direction around, to promote from there to here.
- **Duplicate (`D`):** copy a parameter or a secret to a new name. `Tab` changes the environment in the name, and `Ctrl-p` sends the copy into another account through another AWS profile, after a review.
- **Install with npm:** `npm install -g ssm-tui`. A release now also publishes the npm package.
- **Copy menu (`c`):** copy the name, the ARN, the whole value or the value of one key.
- **Copy view (`z`):** the content alone on the whole screen, to select several lines with the mouse.
- **Data types:** choose the data type when you add a parameter. The form knows which data types need the Advanced tier and which types they allow.
- **Name check:** the name of a new parameter or secret is checked while you type.
- **Production marks:** production items have a red mark, and a change to one asks you to type its name. The option `--prod` marks a whole session as production.
- **Read-only mode:** the option `--read-only` refuses every key that changes something.
- **Header:** the account, the region and who is signed in.
- **Everyday keys:** `g` `G` `Home` `End` and the page keys in the lists and the value, sort with `s` (a new item goes to its place in that order), `Esc` takes the filter off, `n` `N` jump between the matches in the value.
- **Paste:** pasted text goes into text fields only. A list ignores it.
- **Try it without AWS:** `demo/try.sh` starts ssm-tui against a local stand-in for AWS with made-up data, with two accounts.
- A guide (`docs/guide.md`), this changelog and the licence files.

### Changed

- The first screen shows a short quick start, not the README.
- Messages show bottom-right, or top-right over a box, with a count-down. Loading shows as a small box, and the list says when it is loading.
- Adding a parameter takes a second `Enter` in the review box.
- A save is sent to AWS once. If AWS does not answer, the item is read again, and the message says what was found.
- The help page and the history view take the whole screen. The help page opens from the history, compare and copy views too.
- Long lines are wrapped at spaces and after separators, not in the middle of a word.
- Messages for an expired login, missing credentials, a missing permission and a network problem are in plain words and say what to do. One AWS call waits 30 seconds at most.
- The parameter delete box names its keys and says when the typed name does not match. It opens empty every time.
- The install commands in the README take the latest release.
- The crate on crates.io no longer contains the demo and CI files.

### Fixed

- `Ctrl-c` quits from every place. In the Parameter Store filter, the add form and the delete box it typed the letter `c`.
- On Windows a key acted twice in the Parameter Store list, because the key release counted too.
- The data types `json`, `jsonc` and `url` could not be added with the default tier. The form now says that they need the Advanced tier and does not send a mix that AWS refuses.
- A parameter value that could not be read was shown as empty without a word. A message now says how many values could not be read, and why.
- An edit of a SecureString keeps its own KMS key.
- A text that AWS refused is no longer lost: the review box stays open with it.
- The key lines of the forms and views fit a terminal of 80 columns.

## [0.2.1] - 2026-12-23

### Added

- `y` copies the whole value of the selected parameter or secret to the clipboard. It uses `wl-copy`, `xclip`, `xsel`, `pbcopy` or `clip` when one is installed, and the clipboard of the terminal otherwise. A hidden secret is not copied.
- `m` turns the mouse on or off. With the mouse off, a drag selects text.
- The option `--no-mouse` starts with the mouse off.

### Changed

- The message that shows when AWS can't be reached is shorter.

## [0.2.0] - 2026-12-16

### Added

- AWS Secrets Manager: list, view, create, edit, delete and restore secrets, with a key/value form. `Tab` switches between the two services, and `--service` chooses the one to open first.
- Mouse: the wheel scrolls and a click selects.
- The editor comes from `$EDITOR`, with `vim` when it is not set.
- Lists load in the background, and an error shows as a message instead of closing ssm-tui.
- A help page for each service (`?`).

[0.2.2]: https://github.com/sandeshgrangdan/ssm-tui/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/sandeshgrangdan/ssm-tui/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/sandeshgrangdan/ssm-tui/compare/v0.1.6...v0.2.0
