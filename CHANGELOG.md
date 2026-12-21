# Changelog

Newest release first. Twyn shows these notes in Settings → What's new.

## 0.0.2-alpha

- Twyn for desktop: the same Twyn in its own window, with an installer for Windows, macOS and Linux. Double-click to install; no terminal needed. It shares chats, your Me page and your twyns with the terminal app.
- Your twyn has a body: a piece of glass with light at its heart that bends the stars behind it. Grab it and throw it; it spins as hard as you threw and settles back on its own. Touching it makes it glow and chime.
- It shows what it's doing. It becomes a globe while it searches the web, a page while it reads or writes a file, and gets a ring of light while it runs a command, with a few words above it saying what it's on.
- No more answers that appear and then vanish: questions that need looking up are looked up first, and replies only show once they're real answers.
- A quiet spaceship ambience plays in the background. Settings → Sound turns it, the touch sound, or everything down or off.
- Performance mode (Settings → Display) trades the glow and motion for less work on slower computers, and can measure what it saves on yours. It starts on for computers without a graphics card for AI and with 8 GB of memory or less.
- A debug drawer (Ctrl+D) shows live speed, memory, processor and graphics card use, and what your twyn did step by step.
- Updates: Twyn checks once a day for a new version and tells you when one is out. Install it from Settings with one click. Every update is checked against the project's signature before it's installed. Turn automatic checks off in Settings → Updates.
- When you already run a model in another app, Twyn now suggests the one that's loaded and running on your graphics card, instead of simply the biggest.
- If the app serving your model goes to sleep (TabbyAPI, Ollama or LM Studio unloading it when idle), Twyn wakes it when you write, shows real progress while it does, and your twyn sits dark until it's truly back. Twyn also remembers the address it reached your model at, so a model behind a "waker" keeps working.
- Twyn never downloads a model you didn't choose. If your model can't be found, it tells you instead.

Good to know:

- Update checks ask GitHub which version is newest. Nothing about you or your chats is sent.
- The desktop app isn't signed by Apple or Microsoft yet, so the first launch shows a warning (see the README for the one-time step).

## 0.0.1-alpha

The first public preview. Expect rough edges, and keep backups of anything important.

- Chat with an AI model that runs on your own computer. Twyn suggests models that fit your memory, downloads the one you pick, and checks the download before using it.
- Twyn can also use a model you already run in Ollama, LM Studio or TabbyAPI.
- Ask Twyn to check your disk, find files or update software. It asks before it runs a command or saves a file, and you can say no.
- Twyn works through longer jobs step by step. If it can't finish, it tells you what it did and what's left.
- Long conversations: Twyn keeps as much of the chat as your computer can hold, and sums up older parts so it still remembers what you told it earlier.
- Set up reminders and disk or memory checks. Each one needs your approval, and they only run while Twyn is open.
- Your Me page holds what your twyn knows about you. Your twyn adds to it when you share something about yourself, and it's a file you can read and edit at any time.
- Choose a theme, save a problem report that leaves out your chats, send feedback, or erase everything with a factory reset.

Good to know:

- Twyn reads files and lists folders without asking, except private places like hidden folders and key files. After it has read your files, it asks before sending anything to the internet.
- The AI engine and models download from GitHub and Hugging Face.
- Web searches send your search words to outside services: Exa, or DuckDuckGo and Wikipedia if Exa is unavailable. Pages your twyn opens are fetched from the internet.
- If you use a model from another app, your messages and Me page go to wherever that app runs.
