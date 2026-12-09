// Updown  (updown.wire)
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
    wire at_limit_t0 = up & ~down;
    wire at_limit_t1 = c == 4'hf;
    wire at_limit_t2 = down & ~up;
    wire at_limit_t3 = c == 4'd0;
    wire at_limit_t4 = at_limit_t2 ? (at_limit_t3 ? 1'b1 : 1'b0) : 1'b0;
    wire at_limit_t5 = at_limit_t0 ? (at_limit_t1 ? 1'b1 : 1'b0) : at_limit_t4;
    wire [3:0] c_t0 = at_limit_t2 ? (at_limit_t3 ? c : c - 4'd1) : c;
    wire [3:0] c_t1 = at_limit_t0 ? (at_limit_t1 ? c : c + 4'd1) : c_t0;
    wire [3:0] c_t2 = clear ? 4'd0 : c_t1;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= c_t2;
        end
    end
    assign count = c;
    assign at_limit = clear ? 1'b0 : at_limit_t5;
endmodule
