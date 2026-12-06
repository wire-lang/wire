`timescale 1ns / 1ns
module Chain (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] low,
    output wire [3:0] high
);
    wire [3:0] _t4;
    wire [3:0] _t7;
    wire _t5;
    Counter first (.clk(clk), .rst(rst), .en(en), .count(_t4), .wrap(_t5));
    /* verilator lint_off PINCONNECTEMPTY */
    Counter second (.clk(clk), .rst(rst), .en(_t5), .count(_t7), .wrap());
    /* verilator lint_on PINCONNECTEMPTY */
    assign low = _t4;
    assign high = _t7;
endmodule
