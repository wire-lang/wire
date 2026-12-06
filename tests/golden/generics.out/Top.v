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
    wire [8:0] _t17 = {1'd1, a};
    wire [8:0] _t20 = {1'd0, 8'd0};
    wire [8:0] mb = en ? _t17 : _t20;
    wire _t24 = mb[8];
    wire _t26 = _t24 == 1'd1;
    wire [7:0] _t23 = mb[7:0];
    wire [7:0] _t31;
    wire _t9;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t27 = mb[7:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t29 = a + b;
    Delay__N_1__T_bool late (.clk(clk), .rst(rst), .x(en), .y(_t9));
    Delay__N_2__T_u8 _i1 (.clk(clk), .rst(rst), .x(_t29), .y(_t31));
    assign s = {_t11, _t12};
    assign w = {1'd0, a};
    assign m = _t26 ? _t23 : 8'd7;
    assign d = _t31;
    assign e = _t9;
endmodule
