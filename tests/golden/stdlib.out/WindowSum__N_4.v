`timescale 1ns / 1ns
module WindowSum__N_4 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [9:0] sum
);
    wire [9:0] _t21;
    wire [9:0] _t6 = _t21;
    wire [9:0] _t18;
    wire [9:0] _t5 = _t18;
    wire [9:0] _t15;
    wire [9:0] _t4 = _t15;
    wire [9:0] _t10 = {2'd0, x};
    wire [9:0] _t11 = _t10;
    wire [9:0] _t12;
    wire [9:0] _t3 = _t12;
    wire [19:0] _t7 = {_t4, _t3};
    wire [29:0] _t8 = {_t5, _t7};
    wire [39:0] _t9 = {_t6, _t8};
    wire [39:0] taps = _t9;
    wire [9:0] _t22 = taps[9:0];
    wire [9:0] _t23 = taps[19:10];
    wire [9:0] _t24 = _t22 + _t23;
    wire [9:0] _t25 = taps[29:20];
    wire [9:0] _t26 = taps[39:30];
    wire [9:0] _t27 = _t25 + _t26;
    wire [9:0] _t28 = _t24 + _t27;
    wire [9:0] _t1 = _t28;
    wire [9:0] _t13 = {2'd0, x};
    wire [9:0] _t14 = _t13;
    wire [9:0] _t16 = {2'd0, x};
    wire [9:0] _t17 = _t16;
    wire [9:0] _t19 = {2'd0, x};
    wire [9:0] _t20 = _t19;
    delay__N_0__T_u10__D_Sys _i0 (.x(_t11), .y(_t12));
    delay__N_1__T_u10__D_Sys _i1 (.clk(clk), .rst(rst), .x(_t14), .y(_t15));
    delay__N_2__T_u10__D_Sys _i2 (.clk(clk), .rst(rst), .x(_t17), .y(_t18));
    delay__N_3__T_u10__D_Sys _i3 (.clk(clk), .rst(rst), .x(_t20), .y(_t21));
    assign sum = _t1;
endmodule
