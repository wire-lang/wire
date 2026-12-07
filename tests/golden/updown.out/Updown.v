`timescale 1ns / 1ns
module Updown (
    input wire clk,
    input wire rst,
    input wire up,
    input wire down,
    input wire clear,
    output wire [3:0] count,
    output wire at_limit
);
    reg [3:0] c;
    initial c = 4'd0;
    wire _t9 = up & ~down;
    wire _t11 = c == 4'hf;
    wire _t18 = down & ~up;
    wire _t20 = c == 4'd0;
    wire _t28 = _t9 ? (_t11 ? 1'b1 : 1'b0) : _t18 ? (_t20 ? 1'b1 : 1'b0) : 1'b0;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= clear ? 4'd0 : _t9 ? (_t11 ? c : c + 4'd1) : _t18 ? (_t20 ? c : c - 4'd1) : c;
        end
    end
    assign count = c;
    assign at_limit = clear ? 1'b0 : _t28;
endmodule
