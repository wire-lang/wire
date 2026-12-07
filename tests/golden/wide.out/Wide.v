`timescale 1ns / 1ns
module Wide (
    input wire [63:0] a,
    input wire [63:0] b,
    output wire [64:0] sum,
    output wire [127:0] product,
    output wire top
);
    wire [127:0] _t10 = {64'd0, a} * {64'd0, b};
    assign sum = {1'b0, a} + {1'b0, b};
    assign product = _t10;
    assign top = _t10[127];
endmodule
