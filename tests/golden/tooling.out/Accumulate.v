// Accumulate  (tooling.wire)
`timescale 1ns / 1ns
module Accumulate (
    input wire clk,
    input wire rst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] acc;
    initial acc = 4'd0;
    always @(posedge clk) begin
        if (rst) begin
            acc <= 4'd0;
        end else begin
            acc <= acc + x;
        end
    end
    assign y = acc;
endmodule
