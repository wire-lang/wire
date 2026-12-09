// Slow  (consolidation.wire)
`timescale 1ns / 1ns
module Slow (
    input wire clk_half,
    input wire rst_half,
    input wire a,
    output wire y
);
    reg r;
    initial r = 1'b0;
    always @(posedge clk_half) begin
        if (rst_half) begin
            r <= 1'b0;
        end else begin
            r <= a;
        end
    end
    assign y = r;
endmodule
