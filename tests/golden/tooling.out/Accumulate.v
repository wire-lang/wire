`timescale 1ns / 1ns
module Accumulate (
    input wire clk,
    input wire rst,
    input wire [3:0] x,
    output wire [3:0] y
);
    reg [3:0] acc;
    initial acc = 4'd0;
    wire [3:0] _t1 = acc;
    wire [3:0] _t3 = acc + x;
    always @(posedge clk) begin
        if (rst) begin
            acc <= 4'd0;
        end else begin
            acc <= _t3;
        end
    end
    assign y = _t1;
endmodule
