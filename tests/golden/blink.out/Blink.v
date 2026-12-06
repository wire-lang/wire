`timescale 1ns / 1ns
module Blink (
    input wire clk_n,
    input wire rst_n,
    input wire en,
    output wire [3:0] leds,
    output wire tick
);
    /* verilator lint_off SYNCASYNCNET */
    wire [3:0] _t4;
    wire _t5;
    Counter ctr (.clk_n(clk_n), .rst_n(rst_n), .en(en), .count(_t4), .wrap(_t5));
    assign leds = _t4;
    assign tick = _t5;
    /* verilator lint_on SYNCASYNCNET */
endmodule
