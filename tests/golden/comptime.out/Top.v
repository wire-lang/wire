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
    wire [4:0] _t10 = {i, 3'd0};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t11 = 32'd3358200069 >> _t10;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t16;
    wire [7:0] _t18;
    wire [7:0] _t20;
    Step__F_2up__LIMIT_12 _i0 (.clk(clk), .rst(rst), .x(a), .y(_t16));
    Step__F_4down__LIMIT_250 _i1 (.clk(clk), .rst(rst), .x(a), .y(_t18));
    Step__F_5twice_u8__LIMIT_100 _i2 (.clk(clk), .rst(rst), .x(a), .y(_t20));
    assign t = _t11[7:0];
    assign s = 10'd264;
    assign c = 4'd6;
    assign u = _t16;
    assign d = _t18;
    assign w = _t20;
endmodule
