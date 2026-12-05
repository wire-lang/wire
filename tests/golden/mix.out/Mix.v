`timescale 1ns / 1ns
module Mix (
    input wire [3:0] a,
    input wire [3:0] b,
    output wire [3:0] y,
    output wire same
);
    wire [3:0] _t4 = a ^ b;
    wire [3:0] _t5 = 4'd1;
    wire [3:0] _t6 = _t4 + _t5;
    wire [3:0] _t2 = _t6;
    wire _t7 = a == b;
    wire _t3 = _t7;
    assign y = _t2;
    assign same = _t3;
endmodule
