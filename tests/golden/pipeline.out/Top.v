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
    wire [3:0] c_u = $unsigned(c);
    wire [17:0] mul_add_0_out;
    wire [17:0] s = mul_add_0_out;
    wire [7:0] delay_0_out;
    wire signed [3:0] mul_add_0_c = $signed(c_u);
    mul_add mul_add_0 (.clk(clk), .rst(rst), .a(a), .b(b), .c(mul_add_0_c), .out(mul_add_0_out));
    delay__N_2 delay_0 (.clk(clk), .rst(rst), .x(a), .out(delay_0_out));
    assign sum = s[17:1];
    assign neg = s[0];
    assign d = delay_0_out;
endmodule
