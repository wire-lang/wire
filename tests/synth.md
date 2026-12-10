# Synthesis results

The golden corpus in `tests/golden/` includes Wire rewrites of open-source Verilog designs, each a spool with its original's `LICENSE`. This file records what Yosys builds from the Verilog the compiler emits for them, so a change to the Verilog backend shows its cost in area in this file's diff.

Regenerate it with `cargo xtask synth` after accepting new golden output. It was written with Yosys 0.71+164 (git sha1 9e75a4385), and other versions give other counts. Yosys's results also depend on names that do not change the logic: reading the same FemtoRV32 Verilog from different file paths gave between 904 and 1042 cells on Xilinx. Its Xilinx LUT counts also depend on the order of a choice's arms: the six orders of one three-arm choice in FemtoRV32 gave between 537 and 617 LUTs. So a small change in a count can be noise.

- Cells: every cell Yosys reports, except `$scopeinfo`, which only records where an instance was flattened.
- RAM: block RAM and LUT RAM primitives.
- DSP: multiplier blocks.

## `synth_ice40 -dsp`

| Design | Cells | LUTs | Flops | RAM | DSP |
| --- | ---: | ---: | ---: | ---: | ---: |
| async_fifo | 366 | 174 | 180 | 0 | 0 |
| axil_ram | 84 | 32 | 50 | 2 | 0 |
| cic_decimator | 290 | 112 | 110 | 0 | 0 |
| dsp_mult | 133 | 4 | 128 | 0 | 1 |
| femtorv32 | 1116 | 825 | 126 | 4 | 0 |
| spi_master | 112 | 63 | 44 | 0 | 0 |
| uart | 308 | 178 | 80 | 0 | 0 |

## `synth_xilinx -flatten`

| Design | Cells | LUTs | Flops | RAM | DSP |
| --- | ---: | ---: | ---: | ---: | ---: |
| async_fifo | 125 | 31 | 52 | 2 | 0 |
| axil_ram | 88 | 6 | 4 | 1 | 0 |
| cic_decimator | 253 | 80 | 110 | 0 | 0 |
| dsp_mult | 78 | 4 | 0 | 0 | 1 |
| femtorv32 | 1006 | 578 | 191 | 12 | 0 |
| spi_master | 135 | 46 | 44 | 0 | 0 |
| uart | 273 | 77 | 80 | 0 | 0 |
