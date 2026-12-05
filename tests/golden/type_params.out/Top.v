`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    input wire en,
    output wire [15:0] s,
    output wire [8:0] w,
    output wire [7:0] m,
    output wire [7:0] d,
    output wire e
);
    wire [15:0] _t10 = {a, b};
    wire [7:0] _t11 = _t10[7:0];
    wire [7:0] _t12 = _t10[15:8];
    wire [15:0] _t13 = {_t11, _t12};
    wire [15:0] _t3 = _t13;
    wire [8:0] _t14 = {1'd0, a};
    wire [8:0] _t4 = _t14;
    wire _t16 = 1'd1;
    wire [8:0] _t17 = {_t16, a};
    wire _t18 = 1'd0;
    wire [7:0] _t19 = 8'd0;
    wire [8:0] _t20 = {_t18, _t19};
    wire [8:0] _t21 = en ? _t17 : _t20;
    wire [8:0] mb = _t21;
    wire _t24 = mb[8];
    wire _t25 = 1'd1;
    wire _t26 = _t24 == _t25;
    wire [7:0] _t23 = mb[7:0];
    wire [7:0] _t22 = 8'd7;
    wire [7:0] _t28 = _t26 ? _t23 : _t22;
    wire [7:0] _t5 = _t28;
    wire [7:0] _t31;
    wire [7:0] _t6 = _t31;
    wire _t9;
    wire _t7 = _t9;
    wire _t8 = en;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t27 = mb[7:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t29 = a + b;
    wire [7:0] _t30 = _t29;
    Delay__N_1__T_bool late (.clk(clk), .rst(rst), .x(_t8), .y(_t9));
    Delay__N_2__T_u8 _i1 (.clk(clk), .rst(rst), .x(_t30), .y(_t31));
    assign s = _t3;
    assign w = _t4;
    assign m = _t5;
    assign d = _t6;
    assign e = _t7;
endmodule
