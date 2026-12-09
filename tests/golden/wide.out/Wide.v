// Wide  (wide.wire)
`timescale 1ns / 1ns
module Wide (
    input wire [63:0] a,
    input wire [63:0] b,
    output wire [64:0] sum,
    output wire [127:0] product,
    output wire top
);
    assign sum = {1'b0, a} + {1'b0, b};
    assign product = {64'd0, a} * {64'd0, b};
    assign top = product[127];
endmodule
