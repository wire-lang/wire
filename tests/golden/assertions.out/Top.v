// Top  (assertions.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire up,
    input wire down,
    output wire [3:0] count,
    output wire full
);
    wire [3:0] counter_count;
    wire counter_full;
    Updown counter (
        .clk(clk),
        .rst(rst),
        .up(up),
        .down(down),
        .count(counter_count),
        .full(counter_full)
    );
    assign count = counter_count;
    assign full = counter_full;
endmodule
