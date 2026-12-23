# ssm-tui - AWS Parameter Store and Secrets Manager in your terminal

A terminal UI (TUI) to browse, search, create, edit and delete **AWS Systems Manager Parameter Store** parameters and **AWS Secrets Manager** secrets, without leaving the keyboard. Built with [Rust](https://www.rust-lang.org/), [Tokio](https://tokio.rs/) and [Ratatui](https://ratatui.rs/).

<img width="1166" alt="Screenshot 2024-08-17 at 10 50 15 PM" src="https://github.com/user-attachments/assets/2ef5e441-6b99-4eea-86b2-b553bb788cea">

## What you can do

- **Parameter Store:** list, filter by name or content, add, edit in your editor, delete.
- **Secrets Manager:** list, view, create, edit and delete secrets, with a key/value form like the AWS console.
- **Switch** between the two services with `Tab`.
- **Mouse:** scroll with the wheel and click to select. Turn it off with `m` when you want to select text.
- **Copy:** `y` puts the whole value on the clipboard.
- **Stays responsive:** lists load in the background with a spinner, and errors show as a short message instead of closing the TUI.

Press `?` inside the TUI at any time to see the keys for the screen you are on.

## Prerequisite
1. [Install](https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html) and [configure](https://docs.aws.amazon.com/cli/latest/userguide/cli-chap-configure.html) AWS CLI.
2. A terminal editor. ssm-tui opens the one set in `$EDITOR` (for example `export EDITOR=nvim`) and uses [Vim](https://github.com/vim/vim) when `$EDITOR` is not set.
3. Make sure you have [Rust and Cargo](https://www.rust-lang.org/tools/install) installed (Optional).

**Note**: This project is not suitable for production use. It's designed strictly for educational purposes.

## Installation

### From binaries (Linux, macOS, Windows)

- Download the [latest release binary](https://github.com/sandeshgrangdan/ssm-tui/releases) for your system
- Set the `PATH` environment variable

### Install prebuilt binaries via shell script (Linux, macOS)
```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/sandeshgrangdan/ssm-tui/releases/download/v0.2.2/ssm-tui-installer.sh | sh
```

### Install prebuilt binaries via powershell script (Windows)
```bash
powershell -c "irm https://github.com/sandeshgrangdan/ssm-tui/releases/download/v0.2.2/ssm-tui-installer.ps1 | iex"
```

### Cargo

Use this option if your architecture is not supported by the pre-built binaries found on the [releases page](https://github.com/sandeshgrangdan/ssm-tui/releases).

First, install [Rust](https://www.rust-lang.org/tools/install) (using the recommended `rustup` installation method) and then

```bash
cargo install ssm-tui
```
This method will build the binary from source.

To update, run the same command again.
```
git clone git@github.com:sandeshgrangdan/ssm-tui.git
cargo build --release
cd target/release/
./ssm-tui
```

## Usage

```bash
ssm-tui                               # default profile and region, opens Parameter Store
ssm-tui -p my-profile -r us-east-1    # pick an AWS profile and region
ssm-tui --service sm                  # open Secrets Manager first
ssm-tui --no-mouse                    # start with the mouse off (drag selects text)
```

```
$ ssm-tui -h
A TUI for AWS SSM Parameter Store and Secrets Manager

Usage: ssm-tui [OPTIONS]

Options:
  -p, --profile <PROFILE>  Name of your AWS profile [default: None]
  -r, --region <REGION>    AWS Region [default: None]
  -s, --service <SERVICE>  Service to open first: `ps` (Parameter Store) or `sm` (Secrets Manager) [default: ps] [possible values: ps, sm]
      --no-mouse           Start with the mouse off, so that dragging selects text as in any terminal. Press `m` inside the TUI to turn the mouse on or off
  -h, --help               Print help (see more with '--help')
  -V, --version            Print version
```

## The screen

- **Top left:** details of the selected item (type, description, dates...).
- **Top right:** the main keys, the service on screen, and your profile and region.
- **Left panel:** the list. **Right panel:** the value of the selected item.
- **In the list, loading:** while a list loads for the first time, the list panel says "Loading parameters…" (or secrets) instead of staying empty. During a reload the list keeps its items and its title says "reloading…".
- **Top-right corner, loading:** a yellow "Working" box with a spinner and the time taken while a list loads in the background. The keys keep working.
- **Middle of the screen:** a "Please wait" box while an action, such as saving, waits for AWS.
- **Top-right corner, messages:** messages, such as "Saved" (green) or an error from AWS (red). The bar at the bottom of the box shows how long it stays: 4 seconds, 8 for an error, longer for a long text.

## Keys

### Everywhere

| Key | What it does |
| --- | --- |
| `Tab` | Switch between Parameter Store and Secrets Manager |
| `j` `k` / `Down` `Up` | Move in the list, or scroll the value when the right panel is selected |
| `h` `l` / `Left` `Right` | Select the left or right panel |
| `/` | Filter the list. `Enter` or `Esc` closes the filter box and keeps the filter |
| `r` | Reload the list in the background |
| `H` (`Shift` + `h`) | Open the version history of the selected parameter or secret, with the changes between versions |
| `D` (`Shift` + `d`) | Duplicate the selected parameter or secret under a new name |
| `y` | Copy the whole value of the selected parameter or secret to the clipboard |
| `z` | Copy view: show the content alone on the whole screen, to select several lines with the mouse |
| `m` | Turn the mouse on or off |
| `?` | Show or hide the help page (`j` `k` or the wheel scroll it) |
| `Ctrl-c` | Quit |

### Mouse

| Action | What it does |
| --- | --- |
| Wheel over the list | Move up and down the list |
| Wheel over the value | Scroll the value. You don't need to select the panel first |
| Click | Select a list item or a panel |
| `Shift` + drag | Select text while the mouse is on (most Linux and Windows terminals) |
| `Option` + drag | The same in iTerm2 on macOS. In the macOS Terminal app it is `Fn` + drag |
| `m` | Turn the mouse off. A plain drag then selects text, as in any terminal. Press `m` again to turn it back on |

### Duplicating to another environment

Press `D` (`Shift` + `d`) on a parameter or a secret to copy it to a new name, for example from `/dev/product/env` to `/qa/product/env`, and later on to `uat` and `prod`.

```
╭ + Duplicate parameter ───────────────────────────────────────────────────────────╮
│                                                                                  │
│  From:      /dev/product/env                                                     │
│                                                                                  │
│  New name:  /qa/product/env                                                      │
│             ✓ This name is free.                                                 │
│                                                                                  │
│  Copies the value, type, tier, data type, description and KMS key.               │
│  The original is not changed, and an existing name is never overwritten.         │
│  Tab changes the environment in the name: dev → qa → uat → prod.                 │
│                                                                                  │
╰────────────────────────── Tab: next environment   Enter: duplicate   Esc: cancel ╯
```

- **The new name is suggested for you.** When the name has a part that is `dev`, `qa`, `uat` or `prod`, the box opens with the next one already filled in. `Tab` moves on to the one after.
- **Or type any name.** `Left`, `Right`, `Home`, `End` and `Backspace` edit it.
- **`Enter` makes the copy** and selects it in the list, so you can press `e` to change the values that differ in that environment.
- **The name is checked as you type.** It is green with "This name is free" when it can be used, and red when it already exists in the list or is the same as the original. `Enter` does nothing to AWS while it is red.
- **Nothing is overwritten.** If the name was created by someone else after your list loaded, AWS still refuses it, you get a message and the box stays open.
- **What is copied.** For a parameter: the value as it is in AWS now, the type, tier, data type, description and, for a SecureString, the KMS key. For a secret: the value, description, KMS key and tags. Not copied: parameter tags and policies, and the rotation settings, resource policy and replicas of a secret.

### Version history and changes

Press `H` (`Shift` + `h`) on a parameter or a secret to see its earlier versions and what changed.

The left side lists the versions as a timeline, newest first, with the date and how many lines each version added and removed (`+2 -1`). Parameters also show who made the change and any labels. Secrets show their staging labels, such as `AWSPREVIOUS`. The right side shows the changes: lines starting with `+` (green) were added, lines starting with `-` (red) were removed.

Above the changes is a chart with one pair of bars per version, oldest on the left: green bars going up are lines added, red bars going down are lines removed. It shows at a glance when a value changed a lot. The selected version is shown in brackets, such as `[v5]`.

```
╭ Changes per version ──────────── ██ added  ██ removed ╮
│ +4 ┤         ██                                       │
│    │         ██     ██                                │
│  0 ┼────────────────────────────                      │
│ -2 ┤                ██     ██                         │
│       v1     v2     v3    [v4]                        │
│     01 Dec 02 Dec 03 Dec 04 Dec                       │
╰───────────────────────────────────────────────────────╯
```

Under the chart, the details panel answers "who changed this, and when?" for the selected version of a parameter:

```
╭ Details of v5 ──────────────────────────────────────────────────────────╮
│ Changed by:  alice@example.com, using the role AWSReservedSSO_Admin_ab12 │
│ Identity:    arn:aws:sts::123456789012:assumed-role/AWSReservedSSO_Admin │
│              _ab12/alice@example.com                                     │
│ Changed on:  Thu, 17 Dec 2026 14:20:30 UTC (6 days ago)                  │
│ Version:     5   Labels: stable                                          │
│ Type:        SecureString (was String)   Tier: Standard   Data type: text│
│ Description: App settings                                                │
│ KMS key:     alias/aws/ssm                                               │
╰──────────────────────────────────────────────────────────────────────────╯
```

- **Changed by** says who it was in words: the person and the role they used, or the IAM user. **Identity** is the full ARN that AWS recorded.
- A setting that differs from the version before says what it was, such as `SecureString (was String)`, so a change of type, tier, description or KMS key is not missed.
- For a secret, the panel shows the full version id, when it was created and its labels. Secrets Manager does not keep who created a version; look for `PutSecretValue` in CloudTrail for that.

| Key | Action |
| --- | --- |
| `j` / `k` | Go to an older or newer version |
| `h` / `l` or `Tab` | Move between the version list and the changes. In the changes panel `j` / `k` scroll |
| `d` | Change what the right side shows: what this version changed, how it differs from the current version, or its full value |
| `g` | Show or hide the chart |
| `i` | Show or hide the details of the selected version |
| Click | On a bar of the chart or on a version in the list: select that version |
| `y` | Copy the whole value of that version |
| `c` | Copy the details (who, when) and the changes shown, as text to paste into a ticket or a chat |
| `z` | Copy view: the changes shown, alone on the whole screen, to select several lines with the mouse |
| `m` | Turn the mouse off, so that dragging selects any text on screen. Press `m` again to turn it back on |
| `PageDown` / `PageUp`, mouse wheel | Scroll the changes |
| `Esc` or `q` | Close |

Good to know:

- The chart and the details need some room. When both do not fit, the details stay and the chart is left out; press `i` to hide the details and get the chart back.
- The chart needs some room. On a small terminal it is left out, and it is not shown for a single version. When there are more versions than fit, it shows the ones around the selected version.
- Parameter Store keeps the last 100 versions of a parameter.
- Secrets Manager keeps the current and previous versions, and older ones only for a while. ssm-tui reads up to the 20 newest. Opening the history reads these secret values from AWS.
- A secret stored as one line of JSON is compared key by key, so one changed key shows as one changed line.

### Copying text

A terminal gives the mouse either to the program or to text selection, not both. So there are several ways to copy:

- **`y` copies the whole value** of the selected parameter or secret, including the lines that don't fit on screen. This is the quickest way and works whether the mouse is on or off. A secret must be shown with `v` first.
- **`z` opens the copy view.** Selecting several lines on the normal screen also picks up the list on the left, because a terminal selects whole rows. The copy view shows only the content, from the first column and without borders, so a drag selects just that text. The mouse is given to the terminal while it is open; `j`/`k` or the wheel scroll, and `Esc` or `z` goes back. It works on the main screen (the value) and in the history view (the changes shown). A line longer than the screen is wrapped, and is then copied as several lines; use `y` for an exact copy.
- **`m` turns the mouse off.** Dragging then selects text exactly as it does in a normal terminal, and your terminal's own copy shortcut works. The top-right box shows `Mouse: on` or `Mouse: off`. In most terminals the wheel still scrolls the selected panel while the mouse is off.
- **`Shift` + drag** selects text without turning the mouse off. On macOS the key is different: `Option` + drag in iTerm2, `Fn` + drag in the Terminal app. In iTerm2, `Option` + `Cmd` + drag selects a rectangle, which is handy to copy from one panel only.

Start with `ssm-tui --no-mouse` if you prefer the mouse off from the beginning.

`y` uses `wl-copy` (Wayland), `xclip` or `xsel` (X11), `pbcopy` (macOS) or `clip` (Windows) when one is installed. Without one, for example over SSH, it asks the terminal to set the clipboard, which most modern terminals support. A copied value stays in your clipboard, and in any clipboard history tool, until you copy something else.

### Parameter Store

| Key | What it does |
| --- | --- |
| `e` / `Enter` | Edit the selected parameter in your editor |
| `a` | Add a parameter. `Up` `Down` switch between name and description, `Ctrl-s` changes the type, `Ctrl-t` changes the tier, `Ctrl-d` opens the list of data types, `Enter` adds it |
| `Ctrl-d` | Delete the selected parameter. Type its name and press `Enter` to confirm |
| `Esc` | Close a form without doing anything |

Good to know:

- **Editing picks the file type for you.** A value that starts with `{` and ends with `}` opens as a `.json` file. Anything else opens as a `.env` file. Your editor then uses the right syntax highlighting.
- **Nothing is saved unless you change the value.** Close the editor without changes and the parameter is left alone.
- **After adding,** the filter is cleared, the whole list is shown and the cursor is on the new parameter.
- **Data type.** A new parameter has the data type `text` unless you change it. `Ctrl-d` in the add form opens a list of the data types with a short note on each; move with `Up` `Down`, or type a letter to jump (`i` goes to `integer`, then the `ip` ones), and press `Enter` to choose. AWS checks the value against the data type every time the parameter is saved, and refuses a value that does not fit. The choices are `text` (no check), `json`, `jsonc`, `boolean`, `integer`, `float`, `url`, `email`, `hostname`, `ipv4-address`, `ipv6-address`, `binary`, `aws:ec2:image`, `aws:region` and `aws:account:id`.
  - With `text`, `json` or `jsonc` the parameter is added as `{}` and you fill it in with `e`.
  - With any other data type, your editor opens first to ask for the value, because AWS would refuse `{}`. Leave it empty and nothing is added.
  - The data type of an existing parameter is not changed by ssm-tui. When you edit a value, the same data type is sent again, so AWS keeps checking it. A `json` or `jsonc` parameter always opens as a `.json` file.
- **The name is checked as you type.** In the add form the name is green with "This name is free" when it can be used, and red when a parameter with that name already exists. `Enter` on a red name shows the reason as an error message and sends nothing to AWS. The form for a new secret does the same.
- **Adding never overwrites.** If the name already exists you get a message and the existing parameter is kept.
- **The filter looks at names and values,** so you can search for a setting inside a parameter.

### Secrets Manager

Secret values stay hidden until you ask for them, the same as "Retrieve secret value" in the AWS console. Listing secrets only reads their names and details.

| Key | What it does |
| --- | --- |
| `v` | Show the selected secret's value, or hide it again |
| `p` | Switch between the key/value view and the plaintext view |
| `a` | Store a new secret |
| `e` / `Enter` | Edit the selected secret (value and description) |
| `Ctrl-d` | Delete the selected secret, with a 7-30 day waiting period or right away |
| `Ctrl-r` | Restore a secret that is scheduled for deletion |
| `/` | Filter by name, description, tags and any value you already showed |

In the new/edit form:

| Key | What it does |
| --- | --- |
| `Ctrl-s` | Save |
| `Tab` / `Down` / `Enter` | Next field |
| `Shift-Tab` / `Up` | Previous field |
| `Ctrl-n` / `Ctrl-x` | Add / remove a key/value row |
| `Ctrl-p` | Switch between key/value pairs and plaintext |
| `Ctrl-e` | Open the value in your editor (for values with several lines) |
| `Esc` | Cancel |

Good to know:

- **Key/value pairs are stored as JSON,** like the console does. A secret that is not JSON opens in the plaintext tab.
- **Deleting is recoverable by default.** The secret is scheduled for deletion and shown struck out in the list. `Ctrl-r` brings it back. `Ctrl-f` in the delete box deletes right away instead, and that can't be undone.
- **A secret can't be renamed.** The name is fixed once the secret is stored.

## AWS permissions

Your AWS identity needs these actions for the service you use:

| Service | Actions |
| --- | --- |
| Parameter Store | `ssm:DescribeParameters`, `ssm:GetParameter`, `ssm:GetParameters`, `ssm:GetParameterHistory`, `ssm:PutParameter`, `ssm:DeleteParameter` |
| Secrets Manager | `secretsmanager:TagResource` (to duplicate a secret that has tags), `secretsmanager:ListSecrets`, `secretsmanager:DescribeSecret`, `secretsmanager:GetSecretValue`, `secretsmanager:ListSecretVersionIds`, `secretsmanager:CreateSecret`, `secretsmanager:PutSecretValue`, `secretsmanager:UpdateSecret`, `secretsmanager:DeleteSecret`, `secretsmanager:RestoreSecret` |

Encrypted values (SecureString parameters, and secrets with your own KMS key) also need `kms:Decrypt` on that key, and `kms:GenerateDataKey` to write secrets.

If something is missing, the TUI shows the AWS error as a message and keeps running.

## Troubleshooting

- **"Could not list parameters" or "Could not list secrets":** check the profile and region (`-p`, `-r`) and the permissions above.
- **The wrong editor opens:** set `$EDITOR`, for example `export EDITOR=nvim` in your shell profile.
- **Selecting several lines also copies the list on the left:** press `z` for the copy view, which shows the content alone. In iTerm2, `Option` + `Cmd` + drag selects a rectangle instead.
- **Can't select text with the mouse:** press `m` to turn the mouse off, or hold `Shift` while dragging (`Option` in iTerm2, `Fn` in the macOS Terminal app). To copy a whole value, press `y`.
- **`y` copies nothing in iTerm2 over SSH:** allow it in iTerm2 under Settings > General > Selection > "Applications in terminal may access clipboard".
- **`y` says "sent to the terminal clipboard" but paste is empty:** your terminal does not accept clipboard requests. Install `wl-clipboard` (Wayland) or `xclip` (X11).
- **A new parameter or secret is missing after a reload:** AWS can take a few seconds to list it. Press `r` again.

## Setup Instructions (Development)

To get the project up and running, follow these steps:

1. Clone the repository: `git clone git@github.com:sandeshgrangdan/ssm-tui.git`
2. Start the tui: `cargo run`
3. Run the tests: `cargo test`
