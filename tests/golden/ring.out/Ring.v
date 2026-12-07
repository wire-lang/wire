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
    wire [9:0] _t7 = word >> at;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t10 = 4'ha - step;
    wire [3:0] _t17 = at - step;
    assign \bit = _t7[0];
    assign ahead = _t10 <= at ? at - _t10 : at + step;
    assign behind = at < step ? _t17 + 4'ha : _t17;
    assign wide = at;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
