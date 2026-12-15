# Changelog

All notable changes to Wire are listed here. `cargo xtask release` writes each
release from the [Conventional Commits](https://www.conventionalcommits.org)
since the one before.

<!-- changelog -->

## [v0.9.0](https://github.com/wire-lang/wire/compare/v0.8.0...v0.9.0) (2026-12-15)

### Breaking Changes

* elab: take a port's direction from its list

### Features

* cli: take integer literals and bools in --set
* elab: cast u<1> to bool
* elab: bind a type parameter to bool from a comptime bool
* elab: give an undetermined domain the instantiating module's default
* elab: give an instance the fields of its single interface output
* elab: pass verilog attributes through with #[verilog]
* std: mark synchronizer registers with ASYNC_REG

### Bug Fixes

* cli: end the run quietly when its output is closed
* cli: add no ./ to paths when the spool is the current directory
* elab: check the types that nothing uses
* verilog: waive the comparisons Verilator folds through wires and equal operands
* lsp: offer the fields of a variant in its literal

### Performance Improvements

* verilog: read large memory contents from a file

### Improvements

* elab: say what a misplaced attribute is defined on
* elab: label the register and the reset of an async-reset loop
* verilog: waive only the lines Verilator reports
* verilog: name struct fields and array elements, and list a struct port's fields

## [v0.8.0](https://github.com/wire-lang/wire/compare/v0.7.0...v0.8.0) (2026-12-12)

### Breaking Changes

* verilog: name a generic module with one set of arguments as declared
* cli: hold each reset for one edge in wire sim
* elab: reserve names Verilator rejects as signals
* sim: fail an assertion whose condition is poison
* sim: fail an assertion that poison in an enclosing condition decides
* verilog: hash a module name longer than 120 characters

### Features

* lsp: complete by position from a parse of the text before the cursor
* elab: warn about a match arm no value reaches
* lsp: keep the last diagnostics that parsed while a file does not
* lsp: hover on built-in methods, built-in types and enum variants
* elab: read a domain's reset as a value with D.in_reset
* sim: fail a test whose assertions were only skipped for poison
* elab: add sign_extend, signed and reinterpret methods

### Bug Fixes

* formal: fill a memory's initial array with its most common word
* formal: read contents of a memory's first words from an overlay
* verilog: escape randomize, which Verilator lexes as a keyword
* elab: check reserved names in declarations nothing elaborates
* lsp: hover a built-in method only where it is called
* verilog: waive SYNCASYNCNET for an async reset behind a concatenation

### Improvements

* elab: stop observing poison in if and match expressions
* elab: stop observing poison in memory read addresses
* elab: stop observing poison in if and match statements
* verilog: print an array repeat as a replication
* verilog: print a widening multiply at its operands' widths

## [v0.7.0](https://github.com/wire-lang/wire/compare/v0.6.0...v0.7.0) (2026-12-11)

### Features

* cli: color diagnostics, warnings and test results
* elab: warn about signals and assignments nothing reads

## [v0.6.0](https://github.com/wire-lang/wire/compare/v0.5.0...v0.6.0) (2026-12-10)

### Features

* elab: report every error in one run

## [v0.5.0](https://github.com/wire-lang/wire/compare/v0.4.0...v0.5.0) (2026-12-10)

### Features

* cli: wire fmt rewrites sources in the canonical layout
* lsp: answer textDocument/formatting

## [v0.4.0](https://github.com/wire-lang/wire/compare/v0.3.0...v0.4.0) (2026-12-10)

### Breaking Changes

* verilog: name the top module after its source, or as its target says
* elab: give a module a reset port only where the reset is read

### Features

* elab: add the domain field has_reset
* cli: add help and version commands, and print help when run without arguments
* elab: let a memory hold up to 2^24 words and 2^30 bits
* verilog: emit hardware that only assertions read inside ifndef SYNTHESIS
* elab: write part of a memory word with a mask
* elab: read a memory from another domain in a crossing module
* std: add std::math::pow
* std: add std::cdc::SyncBits, a synchronizer for a value that changes one bit at a time
* struct literals as const generic arguments
* elab: #[name] on ports renames their flattened ports
* elab: interface bundles in module bodies
* sim: trace memory words, with #[trace] to override the 32-word limit

### Bug Fixes

* verilog: connect signed instance ports through named signed wires
* verilog: start every emitted module with a timescale directive
* sim: apply an async reset as soon as it is asserted
* std: make past, rose, fell and stable ignore the edges right after a reset
* verilog: a register always in reset reads no next value
* verilog: waive syncasyncnet in the port list
* elab: a type alias's arguments bind no generic parameter
* elab: underline a declaration without its attributes, and an own reset's argument in its domain error

### Performance Improvements

* sim: name signals without printing memory contents
* formal: start a memory whose words all have contents from one constant
* cli: build wire test --verilator testbenches at -O0 and through ccache

### Improvements

* verilog: print constants where they are read
* verilog: drop alias wires, and let named wires and outputs take their operator
* verilog: print identical expressions as one wire
* verilog: drop temporaries that nothing reads
* verilog: print literals as bits, decimal or hex, and constant shift amounts as plain numbers
* verilog: drop registers and sync reads without a name that nothing reads
* verilog: drop named signals and memories that nothing reads
* verilog: print a temporary that one place reads inside its reader
* verilog: name enum variants with localparams
* verilog: share commutative expressions whatever the order of their operands
* verilog: print a chain of tests of one value as a case statement
* verilog: name generated signals and instances after what they belong to
* sim: name instances in traces and messages as the Verilog does
* verilog: let an output that other logic reads keep one name
* verilog: assign runs of equal memory words in loops
* verilog: waive syncasyncnet only where a reset is read at an edge
* verilog: name each module's source and lay out instances by data flow
* std: keep a Fifo's words in a memory with a sync read, so block RAM can hold them
* std: keep an AsyncFifo's words in a memory read in the read domain, so block RAM with two clocks can hold them
* elab: a branch without a type of its own takes another branch's type, in either order
* elab: check static assertions on entering their block
* elab: say that an input left out of a call has no argument, and point at where the body assigns it
* elab: name an instance whose domain arguments are not inferred yet as a call that leaves them out

## [v0.3.0](https://github.com/wire-lang/wire/compare/v0.2.0...v0.3.0) (2026-12-05)

### Features

* cli: complete commands, options, paths and targets in bash, zsh and fish
* install shell completions with homebrew and document them

## [v0.2.0](https://github.com/wire-lang/wire/compare/v0.1.0...v0.2.0) (2026-12-04)

### Features

* install wire with a shell script or Homebrew
* sign releases with packslip and attest their archives

## [v0.1.0](https://github.com/wire-lang/wire/releases/tag/v0.1.0) (2026-12-04)

Initial release.
