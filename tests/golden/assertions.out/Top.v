`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire up,
    input wire down,
    output wire [3:0] count,
    output wire full
);
    wire [3:0] _t6;
    wire [3:0] _t2 = _t6;
    wire _t7;
    wire _t3 = _t7;
    wire _t4 = up;
    wire _t5 = down;
    Updown counter (.clk(clk), .rst(rst), .up(_t4), .down(_t5), .count(_t6), .full(_t7));
    assign count = _t2;
    assign full = _t3;
endmodule
