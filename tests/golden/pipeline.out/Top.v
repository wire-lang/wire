`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    input wire signed [3:0] c,
    output wire [16:0] sum,
    output wire neg,
    output wire [7:0] d
);
    wire [3:0] _t2 = $unsigned(c);
    wire [17:0] _t9;
    wire [17:0] s = _t9;
    wire [7:0] _t14;
    wire signed [3:0] _i0_1_c = $signed(_t2);
    mul_add _i0_1 (.clk(clk), .rst(rst), .a(a), .b(b), .c(_i0_1_c), .out(_t9));
    delay__N_2 _i1 (.clk(clk), .rst(rst), .x(a), .out(_t14));
    assign sum = s[17:1];
    assign neg = s[0];
    assign d = _t14;
endmodule
