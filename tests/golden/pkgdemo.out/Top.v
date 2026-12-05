`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [7:0] sum,
    output wire [7:0] diff,
    output wire [3:0] fast,
    output wire [3:0] slow
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [1:0] _t6 = 2'd0;
    wire [1:0] _t7 = 2'd0;
    wire _t8 = _t6 == _t7;
    wire [7:0] _t9 = a + b;
    wire [1:0] _t10 = 2'd1;
    wire _t11 = _t6 == _t10;
    wire [7:0] _t12 = a - b;
    wire [7:0] _t13 = a ^ b;
    wire [7:0] _t14 = _t11 ? _t12 : _t13;
    wire [7:0] _t15 = _t8 ? _t9 : _t14;
    wire [7:0] _t2 = _t15;
    wire _t16 = b < a;
    wire [1:0] _t17 = 2'd1;
    wire [1:0] _t18 = 2'd2;
    wire [1:0] _t19 = _t16 ? _t17 : _t18;
    wire [1:0] op = _t19;
    wire [1:0] _t21 = 2'd1;
    wire _t22 = op == _t21;
    wire [1:0] _t23 = 2'd0;
    wire _t24 = op == _t23;
    wire [7:0] _t25 = a + b;
    wire [1:0] _t26 = 2'd1;
    wire _t27 = op == _t26;
    wire [7:0] _t28 = a - b;
    wire [7:0] _t29 = a ^ b;
    wire [7:0] _t30 = _t27 ? _t28 : _t29;
    wire [7:0] _t31 = _t24 ? _t25 : _t30;
    wire [7:0] _t32 = 8'd0;
    wire [7:0] _t33 = _t22 ? _t31 : _t32;
    wire [7:0] _t3 = _t33;
    wire [3:0] _t34;
    wire [3:0] _t4 = _t34;
    wire [3:0] _t35;
    wire [3:0] _t5 = _t35;
    Counter__S_3 _i0 (.clk(clk), .rst(rst), .n(_t34));
    Counter _i1 (.clk(clk), .rst(rst), .n(_t35));
    assign sum = _t2;
    assign diff = _t3;
    assign fast = _t4;
    assign slow = _t5;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
