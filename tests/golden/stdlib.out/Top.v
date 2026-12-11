// Top  (stdlib.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    input wire start,
    output wire [9:0] sum,
    output wire started
);
    wire [9:0] WindowSum_0_sum;
    WindowSum WindowSum_0 (.clk(clk), .x(x), .sum(WindowSum_0_sum));
    wire rose_0_y;
    rose rose_0 (.clk(clk), .rst(rst), .x(start), .y(rose_0_y));
    assign sum = WindowSum_0_sum;
    assign started = rose_0_y;
endmodule
