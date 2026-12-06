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
    wire [3:0] _t10 = 4'd10 - step;
    wire _t11 = _t10 <= at;
    wire [3:0] _t12 = at - _t10;
    wire [3:0] _t13 = at + step;
    wire _t16 = at < step;
    wire [3:0] _t17 = at - step;
    wire [3:0] _t18 = _t17 + 4'd10;
    assign \bit = _t7[0];
    assign ahead = _t11 ? _t12 : _t13;
    assign behind = _t16 ? _t18 : _t17;
    assign wide = at;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
