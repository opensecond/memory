<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.svg">
    <img src="docs/readme/hero-light.svg" width="1000" alt="OpenSecond Memory. Tell one AI. They all remember.">
  </picture>
</p>

<p align="center">
  <b>You told Claude Code on Monday. On Thursday, Codex has no idea.</b><br>
  Every AI app keeps its own notes, or none. So you explain the same project again and again.
</p>

<p align="center">
  OpenSecond Memory is a small program on your computer that gives all of them one memory.<br>
  Tell one app something once, and the others know it. When it changes, they know that too.
</p>

<p align="center">
  <a href="#what-changes-for-you"><b>What changes</b></a> &nbsp;·&nbsp;
  <a href="#install"><b>Install</b></a> &nbsp;·&nbsp;
  <a href="#see-it-fix-it-switch-it-off"><b>The UI</b></a> &nbsp;·&nbsp;
  <a href="#why-this-one"><b>Why this one?</b></a> &nbsp;·&nbsp;
  <a href="#connect-your-apps"><b>Your apps</b></a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/story-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/story-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/story-dark.svg">
    <img src="docs/readme/story-light.svg" width="1000" alt="On Monday you tell Claude Code: we moved billing from SQLite to Postgres 17. OpenSecond Memory keeps it. On Thursday you ask Codex which database billing uses, and it answers Postgres 17.">
  </picture>
</p>

## What changes for you

| | Without it | With it |
| --- | --- | --- |
| **New chat** | You explain your project again | It looks up what you said before |
| **Another app** | Codex never heard what you told Claude Code | They share one memory |
| **A decision changes** | The old one keeps coming back | The new one replaces it, and the old one moves to the history |
| **The AI guesses** | Its guess looks as true as your own words | Your word wins |
| **You wonder what it knows** | You dig through files | You open the UI and fix what's wrong |
| **You want it off** | You look for a setting in every app | One switch, for all of them |

## <a name="quickstart"></a>Install

It's free and takes a minute. No account, no API key. On macOS or Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
```

Or with Homebrew: `brew install opensecond/tap/opensecond-memory`.

Then connect the apps you use:

```bash
claude mcp add --scope user opensecond-memory -- opensecond-memory mcp --space personal
codex mcp add opensecond-memory -- opensecond-memory mcp --space personal
```

`--space personal` means one shared memory for everything you do. Facts about a project carry its name, so your projects don't mix. Cursor, Zed and others are [just as quick](#connect-your-apps).

**Now try it.** Tell one app *"We moved billing from SQLite to Postgres 17."* Then open another one and ask *"Which database does our billing use?"*

<details>
<summary><b>Let your AI install it for you</b></summary>

<br>

Paste this into Claude Code, Cursor, Codex, T3 Code, Zed, Antigravity, or any other app that speaks MCP:

```text
Install opensecond-memory and connect it to the app you are running in.

1. Install the binary, then check it with `opensecond-memory --version`.
   macOS and Linux:
   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
   Windows (PowerShell):
   irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex
   Not on PATH? Use the full path from here on: ~/.local/bin/opensecond-memory, or
   %LOCALAPPDATA%\opensecond-memory\bin\opensecond-memory.exe on Windows.

2. Get the config entry: opensecond-memory setup <client> --space personal
   <client> is claude, cursor, codex, t3code, zed or agy (Antigravity). This only prints
   the entry and the file it belongs in. Add --binary <full path> if you need it.
   In any other app, add a stdio MCP server: opensecond-memory mcp --space personal

3. Back up that config file, then merge in this one server. Leave everything else alone.

4. Prove that it works: start the server, send `initialize`, store a test fact with
   memory_remember, find it with memory_recall, then remove it with memory_forget.

5. Tell me the version, the file you changed, where the backup is, and whether I need to
   restart you. Then ask if I also want search by meaning, which runs on my own machine:
   https://github.com/opensecond/memory/blob/main/docs/MODELS.md
```

</details>

<details>
<summary><b>Windows, Cargo, updates, uninstall</b></summary>

<br>

```powershell
irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex
```

```bash
cargo install --git https://github.com/opensecond/memory
```

The installer also keeps itself current:

```bash
installer=https://raw.githubusercontent.com/opensecond/memory/main/install.sh
curl -fsSL $installer | sh -s -- --check-update   # is there a newer one?
curl -fsSL $installer | sh -s -- --update         # fetch it
```

```powershell
$installer = 'https://raw.githubusercontent.com/opensecond/memory/main/install.ps1'
$install = [scriptblock]::Create((irm $installer))
& $install -CheckUpdate
& $install -Update
```

`--version 0.2.4` and `--install-dir /usr/local/bin` pin a release and choose a folder.

To remove it, take it out of your apps and delete the program:

```bash
claude mcp remove opensecond-memory
codex mcp remove opensecond-memory
rm ~/.local/bin/opensecond-memory     # with Homebrew: brew uninstall opensecond-memory
rm -r ~/.opensecond-memory            # this deletes your memories too
```

</details>

## See it, fix it, switch it off

<a name="teach-your-agent-when-to-use-it"></a>Your AI saves what will still matter next time: decisions, preferences, facts and corrections. It doesn't save your whole chats. One command shows you everything it kept:

```bash
opensecond-memory ui
```

<p align="center">
  <picture>
    <!-- "scheme:dark" without a space is on purpose. With the space, GitHub drops the rest of the condition for readers who fixed their theme. -->
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme:dark)" srcset="docs/readme/studio-still-dark.webp">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/readme/studio-still-light.webp">
    <source media="(prefers-color-scheme: dark)" srcset="docs/studio-dark.webp">
    <img src="docs/studio-light.webp" width="870" alt="Memory Studio. A question box sits above a map where every Space is an island in its own color and every memory a point on it. Someone asks: same booking on two phones? The map flies to the two memories that answer. Then someone flips the switch, a line says that memory is off in every app, and one click turns it on again.">
  </picture>
  <br>
  <sub>The memories in this film are made up.</sub>
</p>

- **Ask** it anything, and see which memory the answer came from.
- **Correct** what's wrong, or make it forget. Old versions stay in the history.
- **Switch it off** with one click, in every app at once. Nothing is saved or looked up until you switch it on again, and your memories stay where they are. In a terminal: `opensecond-memory off`, then `on`. It doesn't touch the notes that some apps keep for themselves, like Claude Code.
- **Take it with you.** Your memories are one file, `~/.opensecond-memory/memory.db`. Copy it, back it up, or delete it.

## Why this one?

There are many memory projects, and some have far more users than we do. Three reasons to take this one:

1. **It stays right.** When something changes, the new fact replaces the old one. And every fact says whether it came from you or from the AI, so a guess can't replace your word.
2. **No second AI to pay for.** Some others have an extra model read along and take notes, and that uses up your plan. Here, the AI you already talk to saves the fact itself. It's one small program, with no account and no tracking.
3. **You're in charge.** You can see and correct every memory, make it forget any of them, and switch the whole thing off.

Here is the first one at work. The rare part is Friday: the AI guesses wrong, and your word stays.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/belief-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/belief-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/belief-dark.svg">
    <img src="docs/readme/belief-light.svg" width="1000" alt="Last month you said that billing runs on SQLite, and it was saved. On Monday you say Postgres 17, which replaces SQLite. On Friday the AI guesses MySQL, and the guess is kept out. Asked today, the only answer is Postgres 17.">
  </picture>
</p>

<details>
<summary><b>Try that yourself</b></summary>

<br>

```bash
export OPENSECOND_MEMORY_DB=$(mktemp -d)/try.db   # a memory to throw away

opensecond-memory remember "Billing runs on SQLite" \
  --subject billing --attribute database
# [expanded]
opensecond-memory remember "Billing runs on Postgres 17" \
  --subject billing --attribute database
# [superseded]
opensecond-memory remember "Billing runs on MySQL" \
  --subject billing --attribute database --authority assistant
# [rejected_by_entrenchment]

opensecond-memory recall "what database does billing use?"
# Billing runs on Postgres 17
opensecond-memory stats --history
# every step above, and the reason for it

unset OPENSECOND_MEMORY_DB                        # back to your own
```

</details>

Side by side with others:

| | **OpenSecond Memory** | Your app's own notes | [claude-mem](https://github.com/thedotmack/claude-mem) | [Engram](https://github.com/Gentleman-Programming/engram) | [Mem0](https://github.com/mem0ai/mem0) |
| --- | :---: | :---: | :---: | :---: | :---: |
| One memory for all your AI apps | ✅ | ❌ | ✅ | ✅ | ✅ |
| A new fact replaces the old one | ✅ | Up to the AI | Off by default | ✅ | ❌ |
| Your word beats the AI's guess | ✅ | ❌ | ❌ | Up to the AI | ❌ |
| Saves without a second AI | ✅ | Depends | ❌ | ✅ | ❌ |
| One program, no account | ✅ | ✅ | Needs Node.js | ✅ | ❌ |
| A UI in your browser | ✅ | Mostly files | ✅ | In the terminal | ✅ |
| No tracking | ✅ | Depends | On by default | ✅ | On by default |
| Keeps a diary of your coding sessions | ❌ | ❌ | ✅ | A summary | ✅ |

<sub>From each project's own docs and code, read on January 1, 2027. Is something out of date? [Tell us](https://github.com/opensecond/memory/issues).</sub>

**When another one is the better choice:** take claude-mem if you want that diary. Take Engram if you'd rather stay in the terminal. Take Mem0 if you're building memory into your own product. And if everything fits on one page, a `CLAUDE.md` file is hard to beat.

**Does it find the right thing?** Over 280 questions from ten public memory tests, an AI got 206 right with our memory and 161 with plain keyword search. We haven't run the projects above on the same questions, so we don't say that we beat them. [All the numbers](docs/RESULTS.md)

## Connect your apps

Claude Code and Codex take the commands [above](#install). For Cursor, this prints what to paste, and where:

```bash
opensecond-memory setup cursor --space personal   # or zed, t3code, agy (Antigravity)
```

In any other app that speaks MCP, add `opensecond-memory mcp --space personal` as a stdio server. They can all use the memory at the same time.

Do you have notes already? Bring them along with `opensecond-memory import ./notes/`. Add `--dry-run` to look first.

## More

- <a name="local-models"></a>[**Find things said in other words**](docs/MODELS.md), or in another language. Optional, with small AI models that run on your own computer.
- [**Keep work and private life apart**](docs/REFERENCE.md), and every other command and setting.
- [**How it works inside**](docs/HOW_IT_WORKS.md), and how to extend it.
- <a name="ui-kit"></a>[**Use the UI in your own app**](docs/EMBEDDING_UI.md), in React or plain HTML.
- [**Run it for a whole company**](docs/ENTERPRISE.md), with many users and their own sign-in.

## Privacy

- **Your memories are kept in one file on your computer.** Nothing is tracked.
- **The AI you use sees what it looks up.** That becomes part of your chat, so it goes to the company behind that AI, like everything else you type there.
- **Only your own computer can open the UI.** If you share that computer, you can lock it with a password of your own (`--token`).
- **What you delete stops coming up at once.** A copy stays in the history of your own file, so that you can see what went and why.

## Development

```bash
cargo test --workspace --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo fmt --all -- --check
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

pnpm install && pnpm --filter './packages/*' test
node scripts/sync-standalone-ui.mjs   # after a change to the UI: puts it into the binary
```

Found a wrong answer? [Open an issue](https://github.com/opensecond/memory/issues) with a few made-up facts that show it. Issues are public, so leave your own memories out.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever suits you. The models keep their own: the [Gemma terms](https://ai.google.dev/gemma/terms) for embeddinggemma, Apache-2.0 for the other two.
