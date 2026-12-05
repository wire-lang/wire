`timescale 1ns / 1ns
module Functions (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [7:0] big,
    output wire [3:0] ones,
    output wire [3:0] bits,
    output wire [7:0] mean
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire _t6 = b < a;
    wire [7:0] _t7 = _t6 ? a : b;
    wire [7:0] _t2 = _t7;
    wire _t8 = a[0];
    wire [3:0] _t9 = {3'd0, _t8};
    wire _t10 = a[1];
    wire [3:0] _t11 = {3'd0, _t10};
    wire [3:0] _t12 = _t9 + _t11;
    wire _t13 = a[2];
    wire [3:0] _t14 = {3'd0, _t13};
    wire _t15 = a[3];
    wire [3:0] _t16 = {3'd0, _t15};
    wire [3:0] _t17 = _t14 + _t16;
    wire [3:0] _t18 = _t12 + _t17;
    wire _t19 = a[4];
    wire [3:0] _t20 = {3'd0, _t19};
    wire _t21 = a[5];
    wire [3:0] _t22 = {3'd0, _t21};
    wire [3:0] _t23 = _t20 + _t22;
    wire _t24 = a[6];
    wire [3:0] _t25 = {3'd0, _t24};
    wire _t26 = a[7];
    wire [3:0] _t27 = {3'd0, _t26};
    wire [3:0] _t28 = _t25 + _t27;
    wire [3:0] _t29 = _t23 + _t28;
    wire [3:0] _t30 = _t18 + _t29;
    wire [3:0] _t3 = _t30;
    wire [3:0] _t31 = 4'd10;
    wire [3:0] _t4 = _t31;
    wire [8:0] _t32 = {1'd0, a};
    wire [8:0] _t33 = {1'd0, b};
    wire [8:0] _t34 = _t32 + _t33;
    wire _t35 = 1'd1;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] _t36 = _t34 >> _t35;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t37 = _t36[7:0];
    wire [7:0] _t5 = _t37;
    assign big = _t2;
    assign ones = _t3;
    assign bits = _t4;
    assign mean = _t5;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
