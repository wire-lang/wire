# Wire

Wire is a hardware description language. A design elaborates to a typed synchronous netlist, and the
simulator, the Verilog backend and formal verification all read that one netlist, so they cannot disagree
about what a design does.

## Install

On macOS or Linux, with the install script:

```sh
curl -fsSL https://github.com/wire-lang/wire/releases/latest/download/install.sh | sh
```

It installs `wire` into `~/.local/bin`, and if that directory is not on your `PATH`, it prints the command
that adds it. Set `WIRE_INSTALL_DIR` to install somewhere else, or `WIRE_VERSION` to install another
release, as in `WIRE_VERSION=0.1.0`. Run it again to update.

With Homebrew:

```sh
brew install wire-lang/tap/wire
```

Always include the tap: `brew install wire` on its own installs an unrelated app.

With [mise](https://mise.jdx.dev) 2026.9.2 or later (`mise self-update` updates an older one):

```sh
mise use -g packslip:wire-lang/wire
```

mise installs a release only if a GitHub Actions workflow of wire-lang/wire signed it. `github:wire-lang/wire`
installs from the same releases with mise's GitHub backend, 0.1.0 included. mise holds back a release for its
first 24 hours. From mise 2026.9.10 on, naming its version installs it at once, as in
`mise use -g packslip:wire-lang/wire@0.2.0`.

Or download the archive for your platform from the [releases page](https://github.com/wire-lang/wire/releases)
and check it against `SHA256SUMS`. There are builds for macOS 11 or later on Apple silicon and Intel, and
statically linked builds for Linux on x86-64 and 64-bit Arm. The macOS builds are signed and notarized.

`wire test --verilator` needs [Verilator](https://verilator.org) 5, and `wire formal` needs
[Pono](https://github.com/stanford-centaur/pono). Neither comes with `wire`.

## Shell completion

Homebrew installs completions for bash, zsh and fish. Otherwise, write the script for your shell once:

```sh
wire completions fish > ~/.config/fish/completions/wire.fish
wire completions zsh > ~/.zfunc/_wire  # with ~/.zfunc added to fpath before compinit runs
wire completions bash > ~/.local/share/bash-completion/completions/wire
```

The script asks `wire` for the candidates each time, so it never needs regenerating after an update. bash
needs version 4.4 or later, with bash-completion.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at
your option.
