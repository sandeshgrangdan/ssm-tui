# ssm-tui guide

Everything you may want to look up. For a short start, read the [README](../README.md). Inside ssm-tui, press `?` for the keys.

## Contents

- [Start and sign in](#start-and-sign-in)
- [The screen](#the-screen)
- [The lists](#the-lists)
- [Filter and matches](#filter-and-matches)
- [The value panel](#the-value-panel)
- [Parameters: add, edit, delete](#parameters-add-edit-delete)
- [Secrets: show, add, edit, delete, restore](#secrets-show-add-edit-delete-restore)
- [Before a save: the review box](#before-a-save-the-review-box)
- [Changed by someone else: the conflict box](#changed-by-someone-else-the-conflict-box)
- [Duplicate](#duplicate)
- [Compare](#compare)
- [Promote](#promote)
- [A second AWS account](#a-second-aws-account)
- [History](#history)
- [Copy: keys, copy menu, copy view](#copy-keys-copy-menu-copy-view)
- [Mouse](#mouse)
- [Production marks](#production-marks)
- [Read-only mode](#read-only-mode)
- [Messages](#messages)
- [Data types and limits](#data-types-and-limits)
- [What is read and shown](#what-is-read-and-shown)
- [Troubleshooting](#troubleshooting)
- [Develop and test](#develop-and-test)

## Start and sign in

```
ssm-tui [OPTIONS]

  -p, --profile <PROFILE>  Name of your AWS profile
  -r, --region <REGION>    AWS Region
  -s, --service <SERVICE>  Service to open first: ps (Parameter Store) or sm (Secrets Manager)
      --no-mouse           Start with the mouse off
      --prod               Mark everything in this session as production
      --read-only          Change nothing: every key that adds, edits or deletes is refused
  -h, --help               Print help
  -V, --version            Print version
```

`--service` also takes the long names `parameter-store` and `secrets-manager`.

**Credentials.** ssm-tui uses the AWS SDK, not the AWS CLI. The SDK looks for credentials in the usual places: environment variables, a profile in `~/.aws/config` or `~/.aws/credentials`, a single sign-on login, or the role of a container or an instance. With single sign-on, run `aws sso login --profile NAME` first.

**Profile.** `-p` names it. Without `-p`, the variable `AWS_PROFILE` counts. Keys in the environment (`AWS_ACCESS_KEY_ID`) win over the profile, as in every AWS tool. The header shows the account that AWS reports, so you can see it.

**Region.** `-r` names it. Without `-r`, the region of the profile counts, then `AWS_REGION` or `AWS_DEFAULT_REGION`, then the default profile. If no region is set anywhere, `us-east-1` is used. The header shows the region in use.

**Editor.** ssm-tui opens the program in `$EDITOR`, and `vim` when it is not set. `$EDITOR` may carry options: a graphical editor needs its wait option, for example `EDITOR="code --wait"`. The path of the program must not have spaces. `$VISUAL` is not read. In PowerShell: `$env:EDITOR = "nvim"`.

## The screen

- **Top left:** details of the selected item: name, who changed it last, type, tier, data type, description and date.
- **Top right:** the account, the region, who is signed in, the profile, the service on screen and the main keys. A red `PROD` tag and a `READ-ONLY` tag show here when they apply.
- **Left panel:** the list. Its bottom border says the sort order.
- **Right panel:** the value of the selected item. Before you select one, it shows a quick start.
- **Messages** show bottom-right, or top-right while a box is open. They go away after a few seconds, or with `Esc`.
- **Loading** shows as a small box in the same corner. The keys keep working.
- **Please wait** shows in the middle while an action, such as a save, waits for AWS. The keys wait too.

ssm-tui works on a terminal of 80 columns and 24 rows. More room shows more: at 80 columns the history view has no room for the chart and the details together, and some key lines are shorter.

## The lists

| Key | What it does |
| --- | --- |
| `Tab` | Switch between Parameter Store and Secrets Manager |
| `j` `k` or `↓` `↑` | Move in the list. At the end, the list goes around |
| `h` `l` or `←` `→` | Select the list or the value panel |
| `g` `G` or `Home` `End` | First or last row |
| `PgUp` `PgDn` | Move one screen of rows |
| `s` | Sort by name, or by last change (newest first). The cursor stays on the same item, also when a save moves it |
| `r` | Reload the list in the background |
| `/` | Filter |
| `?` | Help |
| `Ctrl-c` | Quit |

`g`, `G` and the page keys act on the panel that has the focus. After `l`, or a click on the value, they scroll the value.

Each list keeps its own sort order. The order stays through a filter and a reload.

`Ctrl-c` quits from anywhere. In the secret form with a change, in the review box and in the conflict box, the first `Ctrl-c` asks "Discard your change?" and the second one quits. Everywhere else it quits at once, also in the add form of a parameter and in the duplicate box: the name and the description you typed there are gone.

Pasted text goes into a text field only. A list ignores it, so a paste by mistake never runs as keys.

## Filter and matches

| Key | What it does |
| --- | --- |
| `/` | Open the filter box and type |
| `↓` `↑` | Move in the list while you type |
| `Enter` or `Esc` | Close the box. The filter stays on |
| `Esc` in the list | Take the filter off. The cursor stays on the same item |
| `n` `N` | Next or previous match in the value |

- **Parameter Store** looks at names and values, so you can search for a setting inside a parameter.
- **Secrets Manager** looks at names, descriptions, tags and the values that are shown. A hidden value is not looked into.
- The matched part of a name is coloured. In the value, every match is marked and the panel title says `match 2 of 5`.
- Case does not matter.
- The filter is cleared when you switch service with `Tab`, and after you add or duplicate an item, so that the new item is visible.

## The value panel

Select it with `l` or a click. Then `j` `k` scroll one row, `PgUp` `PgDn` one screen, and `g` `G` go to the top or the end. The mouse wheel scrolls it at any time. Long lines are wrapped at spaces and after `,` `;` `&` `/` `=` `?`.

In Secrets Manager, `p` switches between the key/value view and the plaintext view.

## Parameters: add, edit, delete

### Add

Press `a`. The form has a name, the settings and a description.

| Key | What it does |
| --- | --- |
| `↓` `↑` | Switch between the name and the description |
| `Ctrl-s` | Change the type: String, SecureString, StringList |
| `Ctrl-t` | Change the tier: Standard, Advanced, Intelligent-Tiering |
| `Ctrl-d` | Open the list of data types. `↓` `↑` or a letter move, `Enter` chooses, `Esc` goes back |
| `Enter` | Show the new parameter in the review box. A second `Enter` there adds it |
| `Esc` | Close the form. What you typed is kept for next time |

- **The name is checked as you type.** Green with "This name is free" means it can be used. Red means it exists already, or it has a character that AWS does not allow. A name can't start with `aws` or `ssm`.
- **The first value.** With the data type `text`, `json` or `jsonc` the parameter starts as `{}`. Fill it in with `Ctrl-e` in the review box, or with `e` later. With any other data type your editor opens first and asks for the value, because AWS would refuse `{}`.
- **The Advanced tier rule.** The data types `json`, `jsonc` and `url` need the Advanced tier. AWS charges for advanced parameters. The form says so next to the tier, and it does not send a mix that AWS is known to refuse. Press `Ctrl-t` to change the tier.
- **Type and data type.** Some data types do not allow every type. See [Data types and limits](#data-types-and-limits). The form says which key puts it right.
- **A new SecureString uses the AWS managed key** (`alias/aws/ssm`). The add form can't choose another key.
- **Adding never overwrites.** If the name exists, you get a message and the existing parameter is kept.
- **After an add** the form is ready for the next one: the tier is Standard again and the data type is `text`. The type stays as you chose it, so look at it before you add the next parameter.

### Edit

Press `e` or `Enter` on a parameter.

1. ssm-tui reads the parameter from AWS again, so you start from the value as it is now.
2. Your editor opens. A value in `{ }`, or a parameter with the data type `json` or `jsonc`, opens as a `.json` file. Anything else opens as a `.env` file.
3. Close the editor. If you changed nothing, nothing happens.
4. The [review box](#before-a-save-the-review-box) shows your change. Nothing is saved before you press `Enter` there.

The save keeps the type, tier, data type, description and KMS key of the parameter. Spaces and line breaks at the start and the end of the text are removed.

### Delete

Press `Ctrl-d`, type the name of the parameter and press `Enter`. `Esc` cancels. A deleted parameter can't be restored.

## Secrets: show, add, edit, delete, restore

Secret values stay hidden until you ask for them. Listing secrets reads only names and details.

| Key | What it does |
| --- | --- |
| `v` | Show the value of the selected secret, or hide it again |
| `p` | Key/value view or plaintext view |
| `a` | Store a new secret |
| `e` or `Enter` | Edit the selected secret: value and description |
| `Ctrl-d` | Open the delete box |
| `Ctrl-r` | Restore a secret that is scheduled for deletion |

### The form (new and edit)

| Key | What it does |
| --- | --- |
| `Ctrl-s` | Save. A changed secret is shown in the review box first. A new secret is stored at once |
| `Tab`, `↓` or `Enter` | Next field. `Enter` does not save |
| `Shift-Tab` or `↑` | Previous field |
| `Ctrl-n`, `Ctrl-x` | Add or remove a key/value row |
| `Ctrl-p` | Key/value pairs or plaintext |
| `Ctrl-e` | Open the value in your editor, for a value with several lines |
| `Esc` | Cancel. If you typed something, it asks first |

- Key/value pairs are stored as JSON, as the AWS console does. A secret that is not JSON opens as plaintext.
- The name of a new secret is checked as you type. A red name is refused when you press `Ctrl-s`.
- A secret can't be renamed.
- A new secret uses the AWS managed key (`aws/secretsmanager`).

### Delete and restore

In the delete box:

| Key | What it does |
| --- | --- |
| `↑` `↓` | Change the waiting period: 7 to 30 days. It starts at 30 |
| `Ctrl-f` | Switch between "delete now" and a waiting period. It does not delete by itself |
| `Enter` | Delete, after you typed the name of the secret |
| `Esc` | Cancel |

With a waiting period, the secret is only scheduled for deletion. It is struck out in the list, and `Ctrl-r` in the list brings it back. "Delete now" can't be undone.

### Limits

- A binary secret is listed, but it can't be copied, edited, compared or duplicated here.
- A secret that is scheduled for deletion can't be edited, compared or duplicated until you restore it.
- `D` and `C` say so at once for a secret that is scheduled for deletion, and for a binary secret whose value was read. Otherwise the message comes after `Enter`.

## Before a save: the review box

Every change of an existing value goes through this box: an edit, a promotion and a restore. So do a new parameter, a copy made from the compare box and a duplicate into another account. A new secret and a duplicate (`D`) in this account are created at once, without this box: they never overwrite anything. The box shows the lines you add (`+`) and remove (`-`), the number of lines, and the size against the limit, for example `+1 -1 lines · 52 of 4,096 bytes (Standard tier)`.

| Key | What it does |
| --- | --- |
| `Enter` | Check that AWS has no newer version, then save |
| `Ctrl-e` | Edit again. Your text is kept. Not offered where there is nothing to go back to, for example for the copy of a secret |
| `Esc` | Discard, after a question. Only `y` discards |
| `↓` `↑`, `PgUp` `PgDn`, `j` `k`, wheel | Scroll the changes |
| `v` | Show or hide the values, when they came hidden from a secret |

- **Production.** For a production item that exists already you type its name before `Enter` saves. The same goes for a copy made from the compare box, and for an item that is created again after it was deleted. A new parameter from the add form does not ask: you typed its name a moment ago. While you type a name, `j`, `k` and `v` are letters: scroll with the arrows and show values with `Ctrl-v`.
- **Warnings.** The box warns about JSON that is not valid, a line that is not `KEY=VALUE`, and a key that is set twice. A warning does not stop the save. While the values are hidden, a warning gives the number of the line only, not its text.
- **Too large.** A value over the limit is not sent. Press `Ctrl-e` to make it smaller.
- **AWS refused.** The box stays open with the reason and your text. `Enter` tries again.
- **AWS did not answer.** A save is sent once, never twice. ssm-tui then reads the item again and tells you what it found. If it is not known yet whether the save arrived, wait a moment and press `Enter`: the version is checked first.
- **The name was taken meanwhile** (a new item): `Esc`, then `y`, goes back to the form with your value kept.

## Changed by someone else: the conflict box

If a colleague saved the same item while you were editing, `Enter` in the review box does not save. The conflict box opens. It says who changed it and when, and shows three views.

| Key | What it does |
| --- | --- |
| `Tab` | Next view: their change, your change, or the result if you overwrite |
| `m` | Merge: their text stays, with the keys you changed. Offered only when that is safe |
| `o` | Overwrite their version with yours, after one more review |
| `Ctrl-e` | Edit again, now compared with their version |
| `Esc` | Discard your change, after a question |

- `Enter` does nothing in this box. Their work is never overwritten by one key.
- **Merge is safe** when you only changed the values of keys or added keys. If you also changed a comment or the order, the box says so, and you merge by hand with `Ctrl-e`.
- **A secret:** `Ctrl-e` opens the form on their value with your changes where that is safe. Where it is not, the form keeps your text. The form and the next review then say which keys they changed and that a save would take their change back.
- **Settings.** If they changed the type, tier, KMS key or description, the box names them. Your save keeps them as they set them.
- **Deleted meanwhile.** Saving creates the item again. In production you type its name first.

## Duplicate

Press `D` (`Shift-d`) on a parameter or a secret to copy it to a new name.

| Key | What it does |
| --- | --- |
| `Tab` | Change the environment in the name: dev, qa, uat, prod, then dev again |
| `Ctrl-p` | Choose where the copy goes: this account, then each other AWS profile, then this account again |
| `←` `→` `Home` `End` `Backspace` | Edit the name |
| `Enter` | In this account: make the copy at once, without a review box, and select it. In another account: check the name there, then show the review box |
| `Esc` | Cancel |

- When the name has a part `dev`, `qa`, `uat` or `prod`, the box opens with the next one filled in.
- The name is checked as you type. An existing name is never overwritten.
- **Into another account:** the copy goes into this account unless you choose another profile with `Ctrl-p`. The line "Into:" says where it goes. The same name is allowed there. `Enter` asks that account whether the name exists; if it does, nothing is copied. Otherwise the [review box](#before-a-save-the-review-box) says which profile and account it creates the item in. The copy gets the default KMS key of that account, and tags are not copied. If the copy is production, you type its name.
- **Copied for a parameter:** the value as it is in AWS now, type, tier, data type, description and KMS key. Not copied: tags, policies and the allowed pattern.
- **Copied for a secret:** the value, description, KMS key and tags. Not copied: tags that start with `aws:`, rotation settings, the resource policy and replicas.
- The copy of a secret whose value is hidden stays hidden. Press `v` on it to see the value.

## Compare

Press `C` (`Shift-c`) on a parameter or a secret. A box asks what to compare it with.

| Key in the box | What it does |
| --- | --- |
| `Tab` | Next environment in the name: dev, qa, uat, prod, then dev again |
| `Ctrl-p` | Another account: the next AWS profile, then back to this account |
| `Enter` | Read both from AWS and compare them |
| `Esc` | Cancel |

The box says at once whether the other item exists. If it does not, `Enter` offers to create it there as a copy, through the review box. If the copy is production, you type its name there.

The compare view takes the whole screen. The first lines say what is "Here" and "There", with the account and the `PROD` tag. Values that read as keys and values (JSON or `.env` form) are compared key by key: different, only here, only there, same. Other values are compared line by line.

| Key in the view | What it does |
| --- | --- |
| `j` `k` or `↓` `↑` | Move through the keys |
| `PgUp` `PgDn`, `g` `G` | Move a page, or to the first or last key |
| `Enter` | Show both values of the key in full |
| `s` | Show or hide the keys that are the same |
| `v` | Show or hide the values of a secret. They start hidden |
| `y` | Copy this side's value of the key |
| `r` | Read both from AWS again |
| `?` | Help |
| `Esc` | Close |

## Promote

Promote from the compare view. At first "Here" is the source and "There" is the target. Press `x` to turn it around, so that you promote from there to here without opening the compare from the other item.

| Key | What it does |
| --- | --- |
| `Space` | Tick a key that is different or only on the source side |
| `a`, `n` | Tick all such keys, or none |
| `p` | Put the ticked keys into the target |
| `P` | Replace the whole value of the target with the source's |
| `x` | Turn the direction around: here to there, or there to here |

- The arrow in the column titles shows the direction: `HERE →` or `← THERE`. The line above the keys names the item that is written.
- `x` takes the ticks away: they were set for the other direction.
- The points below say "this side" and "the other" for the first direction. After `x` they hold the other way round.

- `p` changes only the ticked keys. The rest of the other text is not touched, and `p` never removes a key on the other side.
- `P` is the only choice for values without keys. The review shows which keys of the other side go.
- Both read this side again first. If it changed, the view is read again, a message says so, and nothing opens.
- Both go through the [review box](#before-a-save-the-review-box). The values of a secret are shown as dots there until you press `v`.
- The other item keeps its type, tier, data type, KMS key and description.
- If the target is production, you type its name. Across accounts, the review says which profile and account it writes into.
- If a colleague changed the target meanwhile, the conflict box opens.
- After a save the view reads both sides again, so promoted keys show as the same.

## A second AWS account

Some products keep all environments in one account, with the environment in the name (`/dev/shop/env`, `/prod/shop/env`). Use `Tab` in the compare box for these.

Others keep each environment in its own account, with the same names. Use `Ctrl-p` in the compare box for these. It goes through the profiles in your AWS config and credentials files.

- The other profile signs in with its own login, never with the keys of this session.
- The box shows the account id and the region of the other profile.
- Whether the other side is production is decided by its own name and its own profile.
- If the profile turns out to be this same account in the same region, the box says "The profile X is this same account" and treats it as this account.
- A profile of this account in another region is another place, with its own items. It is read and written through that profile, and the review says the profile, the account and the region.
- If the other profile is not signed in, the message names the command: `aws sso login --profile X`.
- A copy into another account or another region gets the default KMS key there. A copy of a secret made from the compare box takes the value and the description, not the tags.

## History

Press `H` (`Shift-h`) on a parameter or a secret. The view takes the whole screen.

The left side lists the versions, newest first, with the date and the lines added and removed (`+2 -1`). The right side shows the changes. Above them is a chart with a pair of bars for each version. Under the chart, the details say who changed the version and when.

| Key | What it does |
| --- | --- |
| `j` `k` or `↓` `↑` | Older or newer version |
| `h` `l`, `←` `→` or `Tab` | Version list or changes panel. In the changes panel, `j` `k` scroll |
| `PgUp` `PgDn`, `Space`, wheel | Scroll the changes. Over the version list, the wheel moves through versions |
| `d` | What the right side shows: the changes of this version, the difference from the current version, or the full value |
| `g` | Show or hide the chart |
| `i` | Show or hide the details |
| `/` | Show only the versions that changed a text you type, for example a key such as `DB_HOST`. `Enter` keeps the filter, `Esc` takes it off |
| `y` | Copy the value of that version |
| `c` | Copy the details and the changes shown, to paste into a ticket |
| `z` | Copy view of the changes shown |
| `R` | Restore that version, after a review. It is saved again as a new version |
| `m` | Turn the mouse off, to select text by dragging |
| Click | On a bar or on a version: select it |
| `?` | Help |
| `Esc`, `q` or `H` | Close |

- **Parameters:** Parameter Store keeps the last 100 versions. The details say who changed each version.
- **Secrets:** ssm-tui reads up to the 20 newest versions. Opening the history reads these values from AWS. Secrets Manager does not keep who made a version; look for `PutSecretValue` in CloudTrail.
- A secret stored as one line of JSON is compared key by key.
- A setting that differs from the version before says what it was, such as `SecureString (was String)`.
- **Restore** is refused on the current version and on a version with the same value. If AWS no longer has a version of a secret, a message says so.

## Copy: keys, copy menu, copy view

- **`y`** copies the whole value, also the lines that do not fit on screen. A secret must be shown with `v` first.
- **`c`** opens the copy menu: the name, the ARN, the whole value, or the value of one key. Type letters to jump to a key. `Enter` copies and closes. The message says what was copied, never the value.
- **`z`** opens the copy view: the content alone on the whole screen, without borders, so that a drag selects just that text. `j` `k` scroll, `PgUp` `PgDn` or `Space` move a page, `g` `G` go to the top or the end, `y` copies the whole value, and `Esc`, `q` or `z` go back.
- **`m`** turns the mouse off. A drag then selects text as in any terminal.

`y` uses `wl-copy` (Wayland), `xclip` or `xsel` (X11), `pbcopy` (macOS), `clip` (Windows) or `clip.exe` (WSL) when one is there. Without one, for example over SSH, it asks the terminal to set the clipboard. A copied value stays in your clipboard, and in any clipboard history tool, until you copy something else.

## Mouse

| Action | What it does |
| --- | --- |
| Wheel | Scroll what is under the pointer |
| Click | Select a list item or a panel |
| `Shift` + drag | Select text while the mouse is on (most Linux and Windows terminals) |
| `Option` + drag | The same in iTerm2. In the macOS Terminal app it is `Fn` + drag |
| `m` | Turn the mouse off or on |

Start with `--no-mouse` to have the mouse off from the beginning.

## Production marks

An item counts as production when one of these is true:

- Its name has a part `prod`, `prd` or `production`. Parts are what stands between `/`, `-`, `_` and `.`. So `/prod/shop/env` and `shop-prd-db` count, and `/products/x` does not.
- The profile it is reached through has such a part, for example `shop-prod`.
- You started ssm-tui with `--prod`. Use this for an account whose names do not say so.

**The rule for non-prod:** a part that is joined to `non`, `not` or `pre` before it by `-`, `_` or `.` does not count. `non-prod`, `not-prod` and `pre-prod` are not production. A `/` between them ends that: `/non/prod/x` is production.

What production changes: a red mark in the list, a red `PROD` tag in the header and in the boxes, and a typed name before a save. The name is asked for a change of an item that exists, for a copy made from the compare box, and before a delete as for every item. It is not asked for a new parameter from the add form, a new secret or a duplicate in this account: these create an item under a name you just typed or saw, and never overwrite one.

## Read-only mode

With `--read-only`, every key that adds, edits, deletes, restores or promotes is refused with a message. Looking, comparing, the history and copying all work. A second lock inside the AWS clients stops any request that is not a plain read.

Read-only mode guards against slips. It does not replace IAM: for real protection, use a role that cannot write.

## Messages

| Message | What to do |
| --- | --- |
| Your AWS login has expired | Sign in again (with SSO: `aws sso login --profile NAME`), then press `r` |
| The profile X is not signed in | Run `aws sso login --profile X`, then try again |
| AWS did not answer in time | Check the network or the VPN, then try again. One AWS call waits 30 seconds at most |
| Could not read N of M values | A permission is missing for some parameters. Select one to see the whole reason |
| Read-only mode: nothing can be changed | Start without `--read-only` to edit |
| The name does not match. Nothing was deleted | Type the exact name in the delete box |

An error never closes ssm-tui. A list that failed to load keeps the reason in its panel.

## Data types and limits

| Data type | What AWS accepts | Types allowed |
| --- | --- | --- |
| `text` | Any text, not checked. The default | All |
| `json`, `jsonc` | JSON, or JSON with comments. **Advanced tier** | String, SecureString |
| `url` | A web address. **Advanced tier** | String, SecureString |
| `boolean`, `integer`, `float` | `true` or `false`, a whole number, a number with decimals | String, SecureString |
| `hostname`, `aws:region` | A host name, a region such as `us-east-1` | String, SecureString |
| `binary` | Only the digits 0 and 1, not base64 | String, SecureString |
| `email`, `ipv4-address`, `ipv6-address`, `aws:account:id` | As named | All |
| `aws:ec2:image` | An AMI id | String |

AWS checks the value against the data type at every save. `aws:ec2:image` is checked by AWS after the save, and needs the permission `ec2:DescribeImages`. ssm-tui does not change the data type of an existing parameter.

| Limit | Size |
| --- | --- |
| A parameter in the Standard tier | 4,096 bytes |
| A parameter in the Advanced tier or Intelligent-Tiering | 8,192 bytes |
| A secret | 65,536 bytes |

## What is read and shown

- **Parameter Store** reads every value when the list loads, SecureString included, and decrypts it. The value shows when you select the item, and the filter searches it.
- **Secrets Manager** reads a value only when you press `v`, edit, open the history, compare or duplicate. After an edit or a save the value stays shown until `v` hides it. A compare, the history and a duplicate do not put a hidden value on screen. After a reload, a secret that changed in AWS is hidden again.
- **Editing** writes the value to a temporary file in the system's temporary folder. On Linux and macOS only you can read the file. It is removed when the editor closes. Your editor may keep its own swap, backup or undo files: turn them off if that matters to you (Vim: `noswapfile`, `nobackup`, `noundofile`).

## Troubleshooting

- **Login expired.** Sign in again, then press `r`. Your text in an open review box is kept, so sign in from another terminal and press `Enter` again.
- **Nothing loads.** Look at the header: is it the account and the region you expect? Check `-p` and `-r`, your credentials, and the [permissions](../README.md#permissions). `ssm:DescribeParameters` and `secretsmanager:ListSecrets` must be allowed on all resources (`"Resource": "*"`).
- **Names are listed but some values are missing.** `ssm:GetParameters` or `kms:Decrypt` is missing for them. The message says how many.
- **A profile is the same account.** In the compare box, "The profile X is this same account" means both profiles lead to one account and one region. Change the name with `Tab` instead, or pick another profile with `Ctrl-p`.
- **The header shows another account than your profile.** Keys in the environment (`AWS_ACCESS_KEY_ID`) win over `-p`. Unset them.
- **The wrong editor opens, or none.** Set `$EDITOR`, for example `export EDITOR=nvim`.
- **Can't select text with the mouse.** Press `m`, or hold `Shift` while dragging (`Option` in iTerm2). For several lines, press `z`.
- **`y` says "Sent to the terminal clipboard" but paste is empty.** Your terminal does not accept clipboard requests. On a desktop, install `wl-clipboard` or `xclip`. Over SSH, allow clipboard access in the terminal. Inside tmux, run `tmux set -s set-clipboard on`.
- **A new item is missing after a reload.** AWS can take a few seconds to list it. Press `r` again.

## Develop and test

```bash
git clone https://github.com/sandeshgrangdan/ssm-tui.git
cd ssm-tui
cargo build
cargo test                    # needs no AWS account and no network
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

`make build`, `make test`, `make lint` and `make demo` run the same commands. `pre-commit install` runs the checks before each commit.

- **The stand-in for AWS.** `./demo/try.sh` starts ssm-tui against a local program that plays Parameter Store, Secrets Manager and two AWS accounts, with made-up data. Use it to try a change by hand. [demo/README.md](../demo/README.md) lists its options and how to play a colleague's change or an expired login.
- **The demo picture** in the README is `docs/demo.gif`. To record it again from the made-up data: `cargo build --release`, then `python3 demo/record_demo.py`.
  The steps are in `demo/demo_scenario.py`. It needs Python 3 with Pillow, tmux and the DejaVu fonts. See [demo/README.md](../demo/README.md#record-the-demo-picture).
- **Screen tests** draw the screens at 80x24, 100x30 and 130x34 without a terminal. `SSM_TUI_PRINT_SCREEN=1 cargo test ui:: -- --nocapture` prints them.
- **A release** is made from a tag `vX.Y.Z`. Set the version in `Cargo.toml` and add a section to [CHANGELOG.md](../CHANGELOG.md) first.
- Found a problem? Open an issue at https://github.com/sandeshgrangdan/ssm-tui/issues.
