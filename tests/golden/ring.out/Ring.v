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
    wire _t8 = _t7[0];
    wire _t3 = _t8;
    wire [3:0] _t9 = 4'd10;
    wire [3:0] _t10 = _t9 - step;
    wire _t11 = _t10 <= at;
    wire [3:0] _t12 = at - _t10;
    wire [3:0] _t13 = at + step;
    wire [3:0] _t14 = _t11 ? _t12 : _t13;
    wire [3:0] _t4 = _t14;
    wire _t16 = at < step;
    wire [3:0] _t17 = at - step;
    wire [3:0] _t15 = 4'd10;
    wire [3:0] _t18 = _t17 + _t15;
    wire [3:0] _t19 = _t16 ? _t18 : _t17;
    wire [3:0] _t5 = _t19;
    wire [3:0] _t6 = at;
    assign \bit = _t3;
    assign ahead = _t4;
    assign behind = _t5;
    assign wide = _t6;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
