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
    wire [3:0] _t3 = c;
    wire _t8 = ~down;
    wire _t9 = up & _t8;
    wire _t11 = c == 4'd15;
    wire _t15 = _t11 ? 1'd1 : 1'd0;
    wire _t17 = ~up;
    wire _t18 = down & _t17;
    wire _t20 = c == 4'd0;
    wire _t24 = _t20 ? 1'd1 : 1'd0;
    wire _t26 = _t18 ? _t24 : 1'd0;
    wire _t28 = _t9 ? _t15 : _t26;
    wire _t30 = clear ? 1'd0 : _t28;
    wire _t4 = _t30;
    wire [3:0] _t14 = c + 4'd1;
    wire [3:0] _t16 = _t11 ? c : _t14;
    wire [3:0] _t23 = c - 4'd1;
    wire [3:0] _t25 = _t20 ? c : _t23;
    wire [3:0] _t27 = _t18 ? _t25 : c;
    wire [3:0] _t29 = _t9 ? _t16 : _t27;
    wire [3:0] _t31 = clear ? 4'd0 : _t29;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t31;
        end
    end
    assign count = _t3;
    assign at_limit = _t4;
endmodule
