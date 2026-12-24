"""What the demo GIF shows, step by step.

`record_demo.py` plays these steps in ssm-tui and makes the GIF from them:

    python3 demo/record_demo.py

The command writes docs/demo.gif, the picture at the top of README.md. To
show something new, add steps for it here and run the command again.

All names in this file, such as /dev/shop/env, are made up. They
come from the stand-in for AWS, mock_aws.py. If you change its data, change
the names here too.

A step does one thing
---------------------
    {"wait_for": "text"}    wait until this text is on the screen
    {"key": "Down"}         press a key
    {"type": "shop"}        type text: each letter gets its own frame
    {"pause": 1.5}          keep the last screen 1.5 seconds longer
    {"watch": 3}            record for 3 seconds what moves on its own

Words that say more about a step
--------------------------------
    "hold": 1.5       the screen stays this many seconds in the GIF (0.5 if you leave it out)
    "times": 3        press the key 3 times: each press gets its own frame
    "each": 0.12      seconds for each typed letter (0.1 if you leave it out)
    "expect": "text"  the step is finished only when this text is on the screen.
                      If the text does not come, the recording stops with an error.
                      `expect` and `wait_for` also take a list of texts:
                      ["one", "two"] means that both must be on the screen.
    "show": False     do the step, but leave its screen out of the GIF
    "say": "text"     write this text under the screen, to say what the key does
    "label": "Tab ↓"  write this under the screen instead of the name of the key
    "watch": 3        after a key: record for 3 seconds what moves on its own
    "every": 0.25     seconds between two frames of a `watch` (0.25 if you leave it out)
    "after": "text"   start a `watch` only when this text is on the screen

Keys
----
One character is typed as it is: "/", "?", "H".
Other keys have names: Enter, Esc, Tab, Up, Down, Left, Right, Space,
Backspace, PageUp, PageDown, Home, End. Write Ctrl-d for d with Ctrl held down.

Good to know
------------
- After a step the recorder waits until the screen stops changing. Only then
  does it take the frame. So `hold` is how long you see a screen in the GIF.
  It says nothing about how fast ssm-tui is.
- Use `expect` on the steps that matter. When the program or the data
  changes, the recording then stops with an error, and you do not get a GIF
  that shows the wrong thing.
- The first frame is the picture for people who have moving pictures turned
  off. Make it a screen that is worth looking at.
- Use "show": False for a screen that only gets in the way: one that looks
  empty or like an error for a moment, before the next key fills it.
- Each typed letter of a filter selects the first row of the list again.
  Start to type while the first row is selected. Otherwise the selection
  jumps away and back, and the whole screen flashes.
- With SHOW_KEYS, the line under the screen shows the key of each step, and
  for a `type` step the letters typed so far. A step with "show": False has
  no frame, so its key is not shown: name it in the `label` of the next step.
- A message of ssm-tui counts down for a few seconds, and a spinner turns
  while data loads. A normal step waits until they are gone, so its frame does
  not show them. To show them, use `watch`:  {"key": "y", "watch": 3}
- The frames of a `watch` are taken at fixed times, so they differ a little
  from one recording to the next. All other frames come out the same, except
  for dates and times: the stand-in counts them back from the moment it starts.
- With `watch`, a text in `expect` must show up at some moment in those
  seconds. It need not stay.
"""

# Columns and lines of the screen. The history view needs the most room.
# - On 36 lines it shows the chart, the details and the start of the changes
#   at once. With the details hidden (`i`), the changes box is tall enough
#   for the whole value of /dev/shop/env, so every changed line is in sight.
# - On 33 lines the chart comes and goes from one version to the next.
# - 110 columns make a picture of about 1000 pixels. The README shows it 900
#   wide, where the letters are still easy to read.
SCREEN = (110, 36)

# Options for ssm-tui. The region is only shown on the screen: every call goes
# to the stand-in. A profile is not allowed here.
PROGRAM_ARGS = ["--region", "us-east-1"]

# Options for the stand-in. For example ["--delay", "0.3"] makes it answer
# slowly. `python3 demo/mock_aws.py --help` lists them.
STAND_IN_ARGS = []

# True: under the screen, the GIF shows the key that was pressed, and the
# text in `say` of the step. False: only the `say` texts. With False and no
# `say` in any step, the GIF is the screen alone.
SHOW_KEYS = True

# While one of these texts is on the screen, ssm-tui is waiting for an answer.
# No frame is taken until the text is gone.
BUSY = ["Please wait", "⟳ Working", "Loading…"]

STEPS = [
    # Start. ssm-tui opens with a welcome text and no row selected. That
    # screen is left out: the GIF starts with a parameter and its value. The
    # header says which account this is and who you are there.
    {"wait_for": ["PS (All)", "/dev/shop/env"], "show": False},
    {
        "key": "Down",
        "hold": 3.2,
        "expect": ["- [/dev/billing/env]", "Account: 123456789012", "User: demo.user"],
        "say": "Parameter Store. The header says which account, and who you are",
    },

    # Filter the list: `/` opens the box, then type. The part of each name
    # that matches is coloured.
    {"key": "/", "hold": 0.7, "say": "Filter the list"},
    {
        "type": "shop",
        "each": 0.2,
        "hold": 1.8,
        "expect": ["> shop", "PS (shop)"],
        "say": "Filter the list: the matching part of each name is coloured",
    },
    {"key": "Enter", "hold": 0.8, "say": "Close the box. The filter stays on"},

    # Move down to /dev/shop/env. Its value is on the right.
    {"key": "Down", "hold": 0.5, "expect": "- [/dev/shop/api-token]", "say": "Move down"},
    {
        "key": "Down",
        "hold": 2.4,
        "expect": ["- [/dev/shop/env]", "SEARCH_API_URL"],
        "say": "The value of the selected parameter is on the right",
    },

    # Its history: a chart of all versions, and who changed this one and when.
    # The first of these screens has the most to read, so it stays longest.
    {
        "key": "H",
        "hold": 3.2,
        "expect": ["History - Parameter Store - /dev/shop/env", "Changes per version", "Details of v6"],
        "say": "History: every version, with a chart, and who changed it and when",
    },
    # `i` hides the details. The changes of the version then have the room
    # to show the three lines that it changed.
    {
        "key": "i",
        "hold": 2.8,
        "expect": ["Changes in this version: v5 → v6", "- SESSION_TTL_MINUTES=120", "+ SEARCH_API_URL"],
        "say": "Hide the details: the lines that this version changed",
    },
    {
        "key": "Down",
        "hold": 2.0,
        "expect": ["Changes in this version: v4 → v5", "+ NEW_CHECKOUT_ENABLED=true"],
        "say": "An older version",
    },
    {"key": "Esc", "hold": 0.5, "expect": "- [/dev/shop/env]", "say": "Close the history"},

    # Compare with the next environment. The box suggests /qa/shop/env and
    # says at once that it exists.
    {
        "key": "C",
        "hold": 2.4,
        "expect": ["Compare /dev/shop/env with:", "/qa/shop/env", "It exists there"],
        "say": "Compare with the next environment: dev with qa",
    },
    {
        "key": "Enter",
        "hold": 3.2,
        "expect": ["Compare two parameters", "10 different · 2 only here"],
        "say": "Key by key: what differs, and what is only in dev",
    },
    # Tick the two keys that qa does not have yet. They are the last two.
    {"key": "G", "hold": 0.7, "say": "Go to the last key"},
    {"key": "Space", "hold": 0.8, "expect": "1 ticked of 12", "say": "Tick it"},
    {"key": "Up", "hold": 0.5, "say": "Move up"},
    {"key": "Space", "hold": 1.6, "expect": "2 ticked of 12", "say": "Tick the two keys that qa does not have yet"},
    # Promote them. Nothing is saved before Enter in the review box.
    {
        "key": "p",
        "hold": 3.4,
        "expect": ["Save /qa/shop/env?", "Promote 2 keys from /dev/shop/env", "+ NEW_CHECKOUT_ENABLED=true"],
        "say": "Promote them. The review box shows the change before it is saved",
    },
    # Enter saves. The message counts down, so this step uses `watch`: 3
    # seconds of it, a frame every half second, from the moment the message
    # is there. The view has read both sides again: nothing is "only here".
    {
        "key": "Enter",
        "watch": 3.0,
        "every": 0.5,
        "after": ["Done", "0 only here"],
        "expect": ["Promoted 2 keys into `/qa/shop/env`"],
        "say": "Save. qa has the two keys now",
    },
    # Wait until the message is gone, then close the compare view.
    {"wait_for": "Space ticks a key", "expect": "0 only here", "show": False},
    {"key": "Esc", "hold": 0.6, "expect": "- [/dev/shop/env]", "say": "Close the compare view"},

    # Secrets Manager. Until a secret is selected, the right side is a welcome
    # text. That screen is left out, so the next step names both keys.
    {"key": "Tab", "show": False, "expect": ["Secrets (All)", "dev/shop/db"]},
    {
        "key": "Down",
        "label": "Tab ↓",
        "hold": 2.2,
        "expect": ["Secret value - [dev/shop/db]", "The secret value is hidden."],
        "say": "Secrets Manager: a value stays hidden until you ask for it",
    },
    # `v` shows the value of the secret.
    {
        "key": "v",
        "hold": 2.6,
        "expect": ["AWSCURRENT - [dev/shop/db]", "demo-only-password"],
        "say": "Show the value",
    },

    # Back to the list of parameters, where the GIF began.
    {
        "key": "Tab",
        "hold": 2.2,
        "expect": ["PS (All)", "- [/dev/shop/env]"],
        "say": "Back to Parameter Store",
    },
]
