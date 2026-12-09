// Ring  (ring.wire)
`timescale 1ns / 1ns
module Ring (
    input wire [9:0] word,
    input wire [3:0] at,
    input wire [3:0] step,
    output wire \bit ,
    output wire [3:0] ahead,
    output wire [3:0] behind,
    output wire [3:0] wide
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [9:0] bit_t0 = word >> at;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] ahead_t0 = 4'ha - step;
    wire [3:0] behind_t0 = at - step;
    assign \bit = bit_t0[0];
    assign ahead = ahead_t0 <= at ? at - ahead_t0 : at + step;
    assign behind = at < step ? behind_t0 + 4'ha : behind_t0;
    assign wide = at;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
