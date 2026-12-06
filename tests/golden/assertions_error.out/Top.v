`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n
);
    wire [3:0] _t3;
    Count _i0 (.clk(clk), .rst(rst), .en(en), .n(_t3));
    assign n = _t3;
endmodule
