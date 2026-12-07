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
    wire [8:0] mb = en ? {1'b1, a} : {1'b0, 8'd0};
    wire [7:0] _t31;
    wire _t9;
    wire [7:0] _t29 = a + b;
    Delay__N_1__T_bool late (.clk(clk), .rst(rst), .x(en), .y(_t9));
    Delay__N_2__T_u8 _i1 (.clk(clk), .rst(rst), .x(_t29), .y(_t31));
    assign s = {_t10[7:0], _t10[15:8]};
    assign w = {1'b0, a};
    assign m = mb[8] == 1'b1 ? mb[7:0] : 8'd7;
    assign d = _t31;
    assign e = _t9;
endmodule
