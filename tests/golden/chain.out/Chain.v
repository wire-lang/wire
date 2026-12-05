`timescale 1ns / 1ns
module Chain (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] low,
    output wire [3:0] high
);
    wire [3:0] _t4;
    wire [3:0] _t1 = _t4;
    wire [3:0] _t7;
    wire [3:0] _t2 = _t7;
    wire _t3 = en;
    wire _t5;
    wire _t6 = _t5;
    Counter first (.clk(clk), .rst(rst), .en(_t3), .count(_t4), .wrap(_t5));
    /* verilator lint_off PINCONNECTEMPTY */
    Counter second (.clk(clk), .rst(rst), .en(_t6), .count(_t7), .wrap());
    /* verilator lint_on PINCONNECTEMPTY */
    assign low = _t1;
    assign high = _t2;
endmodule
