`timescale 1ns / 1ns
module Mix (
    input wire [3:0] a,
    input wire [3:0] b,
    output wire [3:0] y,
    output wire same
);
    wire [3:0] _t4 = a ^ b;
    assign y = _t4 + 4'd1;
    assign same = a == b;
endmodule
