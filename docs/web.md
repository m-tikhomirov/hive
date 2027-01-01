# Hive in your browser

`hivectl web` opens a page for watching and steering your agents: every agent in
one picture, each conversation as it happens, and the questions that wait for you.

```sh
hivectl daemon start           # the page never starts the daemon
hivectl web                    # opens your browser; Ctrl-C closes the page
hivectl web --port 0 --no-open # any free port; only print the link
```

The command prints a link and opens your browser. It keeps serving the page until Ctrl-C.
Closing the page or stopping the command never stops an agent.

## Contents

- [Views](#views)
- [Conversations](#conversations)
- [Start an agent](#start-an-agent)
- [Keys](#keys)
- [Comb](#comb)
- [Options](#options)
- [Who can open the page](#who-can-open-the-page)
- [Open it from another computer](#open-it-from-another-computer)
- [Limits and troubleshooting](#limits-and-troubleshooting)

## Views

| View | Shows |
| --- | --- |
| **Hive** | Every agent as a cell, grouped by machine and placed next to the agent that started it. Pick an empty cell to start an agent there. |
| **Chats** | One conversation, with the list of agents beside it |
| **Needs you** | Every open question, each with its answer form |
| **Machines** | The machines in your mesh, their projects, roles and agents |
| **Logins** | Logins and groups, the agents on each, how much of each limit is used, and which need a new sign-in |

A cell shows what its agent is doing:

| Cell | Meaning |
| --- | --- |
| Filled | Working |
| Outlined | Idle |
| Red, "needs you" | Waiting for your answer |
| Half filled, "at limit" | Waiting until its login has room again |
| Red outline, "failed" | It stopped because of a problem. Resume it to continue. |
| Dashed, "offline" | Its machine is not connected; the page shows what was last known |
| Faint, "ended" | It has left the tree. Open it to see whether it "finished". |

The last 50 agents that ended while the page was open stay in the picture until you load
the page again, or until their machine leaves the list.

Colors follow your system's light or dark setting. The button in the bottom corner
of the sidebar chooses one for this browser. The page title counts the open questions.

## Conversations

Select an agent to open its conversation. It shows messages, answers as they are
written, commands with their output, and questions. **Show earlier messages** loads
older history.

Enter sends a message, and Shift+Enter starts a new line. While an agent works,
choose when your message arrives:

- **After this turn** queues it. The agent reads it when the current turn ends.
- **Right away** adds it to the current turn. Where the agent cannot take that, the
  choice is **Interrupt now**: it ends the current turn and delivers your message next.

The square button interrupts the current turn. The menu beside it holds these actions:

| Action | Effect |
| --- | --- |
| Rename | Changes the name shown everywhere. Only an agent's own machine can do this. |
| Stop | Pauses the agent and keeps its queued messages |
| Resume | Continues an agent that was stopped or that failed |
| End agent | Ends it for good. Its conversation stays readable. |

[Stop, resume, interrupt, complete, terminate](cli-reference.md#stop-resume-interrupt-complete-terminate)
explains these actions in full.

If the connection breaks while you send something, the page says so and keeps your
text. Sending the same text again repeats the same request, so Hive never acts on it twice.
That also holds when you choose another moment for it to arrive, or have to sign in with a
new link in between. Loading the page again forgets the text and what became of it; look at
the conversation before you send the same words once more. To send the same words as a new
message, empty the box first.

## Start an agent

**New agent** asks for a task. The rest has defaults: where it works, its role, name,
login and model, and what it may change. New agents start in the directory where you
ran `hivectl web`. On another machine, choose one of its shared projects instead of a
directory, and one of the roles that it lists for that project. If that machine goes
offline while you fill in the form, the agent does not start anywhere else: wait for the
machine, or choose another one.

**Full access** turns off the provider's sandbox. The agent then acts as your user;
read the [security model](../README.md#security-model) first.

## Keys

| Key | Action |
| --- | --- |
| Ctrl-K, or Cmd-K on macOS | Find an agent or a view |
| Tab, then Enter | Reach and use any agent, link or button |
| Escape | Close a dialog or menu |

## Comb

While `comb web` runs on its usual port, the sidebar has a link to it. That page is for
reading and reviewing what your agents wrote down:
see [Comb in your browser](../comb/README.md#comb-in-your-browser). Each page asks for its
own link once.

## Options

| Option | Meaning |
| --- | --- |
| `--port PORT` | Port to listen on. The default is 4483; 0 picks a free one. |
| `--no-open` | Print the link without opening a browser |

`hivectl web` shows one installation. Use the global `--state-dir` to open another.

## Who can open the page

The page listens on `127.0.0.1` only, so other computers cannot reach it. Programs and
other users on this computer can load the empty page, but everything about your agents,
and every action, needs the key at the end of the link. The key is new each time the
command starts and works until it stops.

The command does not show the key in the system's list of processes. It opens the browser
with a different key, which works once and for one minute.

Anyone with the link controls your agents, including ones with full access. Keep it
private, as you would keep the state directory. The browser remembers the key for later
visits; links from an earlier run stop working. Opening the new link in one tab is enough
for the others.

The page loads nothing from the internet and sends nothing there.

## Open it from another computer

Forward the port over SSH, and keep the same number on both sides:

```sh
ssh -L 4483:127.0.0.1:4483 user@workstation
```

Run `hivectl web --no-open` in that session and open the printed link in the browser on
your own computer. On a [mesh](cli-reference.md#distributed-hive-membership), one page
already shows the agents of every connected machine.

## Limits and troubleshooting

- **"Hive is not answering"**: the daemon is stopped or restarting. The page keeps what
  it knew and reconnects by itself. Check `hivectl daemon status`.
- **"Connecting again. Is hivectl web still running?"**: the command has stopped. Start it
  again and open the new link.
- **"This port is already in use"**: another page is open, or another program uses the
  port. Choose another with `--port`.
- **No browser opens, or it can't find the file**: use the printed link. On Linux the
  command needs `xdg-open`, and some packaged browsers can't read temporary files.
- **"Hive is open in too many windows"**: a browser keeps four of its visible Hive windows
  or tabs up to date. Close one, and the next one continues. Hidden tabs do not count,
  except one that keeps the count in its title.
- A remote agent's text appears when it is recorded, not while it is being written.
- Up to 12 conversations can be followed at once, counting every browser.
- The page does not change configuration, logins or membership, delete agents, or attach
  files. Use `hivectl` for those.
