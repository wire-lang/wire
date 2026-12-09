// Chain  (chain.wire)
`timescale 1ns / 1ns
module Chain (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] low,
    output wire [3:0] high
);
    wire [3:0] first_count;
    wire first_wrap;
    Counter first (.clk(clk), .rst(rst), .en(en), .count(first_count), .wrap(first_wrap));
    wire [3:0] second_count;
    /* verilator lint_off PINCONNECTEMPTY */
    Counter second (.clk(clk), .rst(rst), .en(first_wrap), .count(second_count), .wrap());
    /* verilator lint_on PINCONNECTEMPTY */
    assign low = first_count;
    assign high = second_count;
endmodule
