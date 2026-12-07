`timescale 1ns / 1ns
module Blink (
    input wire clk_n,
    input wire rst_n,
    input wire en,
    output wire [3:0] leds,
    output wire tick
);
    /* verilator lint_off SYNCASYNCNET */
    wire [3:0] ctr_count;
    wire ctr_wrap;
    Counter ctr (.clk_n(clk_n), .rst_n(rst_n), .en(en), .count(ctr_count), .wrap(ctr_wrap));
    assign leds = ctr_count;
    assign tick = ctr_wrap;
    /* verilator lint_on SYNCASYNCNET */
endmodule
