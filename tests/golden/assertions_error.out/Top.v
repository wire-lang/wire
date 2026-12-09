// Top  (assertions_error.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n
);
    wire [3:0] Count_0_n;
    Count Count_0 (.clk(clk), .rst(rst), .en(en), .n(Count_0_n));
    assign n = Count_0_n;
endmodule
