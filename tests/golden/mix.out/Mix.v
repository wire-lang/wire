// Mix  (mix.wire)
`timescale 1ns / 1ns
module Mix (
    input wire [3:0] a,
    input wire [3:0] b,
    output wire [3:0] y,
    output wire same
);
    assign y = (a ^ b) + 4'd1;
    assign same = a == b;
endmodule
