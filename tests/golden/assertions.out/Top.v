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
    wire _t7;
    Updown counter (.clk(clk), .rst(rst), .up(up), .down(down), .count(_t6), .full(_t7));
    assign count = _t6;
    assign full = _t7;
endmodule
