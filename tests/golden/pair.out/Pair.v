// Pair  (pair.wire)
`timescale 1ns / 1ns
module Pair (
    input wire clk,
    input wire rst,
    input wire fclk,
    input wire frst,
    input wire a,
    input wire b,
    output wire x,
    output wire y
);
    reg slow;
    initial slow = 1'b0;
    reg fast;
    initial fast = 1'b0;
    always @(posedge clk) begin
        if (rst) begin
            slow <= 1'b0;
        end else begin
            slow <= a;
        end
    end
    always @(posedge fclk) begin
        if (frst) begin
            fast <= 1'b0;
        end else begin
            fast <= b;
        end
    end
    assign x = slow;
    assign y = fast;
endmodule
