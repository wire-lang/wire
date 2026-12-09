// Decade  (decade.wire)
`timescale 1ns / 1ns
module Decade (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [7:0] count,
    output wire done
);
    reg [7:0] c;
    initial c = 8'd0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
        end else begin
            c <= done ? 8'd0 : en ? c + 8'd1 : c;
        end
    end
    assign count = c;
    assign done = c == 8'd9;
endmodule
