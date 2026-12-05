`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [1:0] i,
    output wire [7:0] t,
    output wire [9:0] s,
    output wire [3:0] c,
    output wire [7:0] u,
    output wire [7:0] d,
    output wire [7:0] w
);
    wire [31:0] _t8 = 32'd3358200069;
    wire [2:0] _t9 = 3'd0;
    wire [4:0] _t10 = {i, _t9};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t11 = _t8 >> _t10;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t12 = _t11[7:0];
    wire [7:0] _t2 = _t12;
    wire [9:0] _t13 = 10'd264;
    wire [9:0] _t3 = _t13;
    wire [3:0] _t14 = 4'd6;
    wire [3:0] _t4 = _t14;
    wire [7:0] _t16;
    wire [7:0] _t5 = _t16;
    wire [7:0] _t18;
    wire [7:0] _t6 = _t18;
    wire [7:0] _t20;
    wire [7:0] _t7 = _t20;
    wire [7:0] _t15 = a;
    wire [7:0] _t17 = a;
    wire [7:0] _t19 = a;
    Step__F_2up__LIMIT_12 _i0 (.clk(clk), .rst(rst), .x(_t15), .y(_t16));
    Step__F_4down__LIMIT_250 _i1 (.clk(clk), .rst(rst), .x(_t17), .y(_t18));
    Step__F_5twice_u8__LIMIT_100 _i2 (.clk(clk), .rst(rst), .x(_t19), .y(_t20));
    assign t = _t2;
    assign s = _t3;
    assign c = _t4;
    assign u = _t5;
    assign d = _t6;
    assign w = _t7;
endmodule
