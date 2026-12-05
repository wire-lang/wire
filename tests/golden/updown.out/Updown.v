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
    wire _t6 = 1'd0;
    wire _t8 = ~down;
    wire _t9 = up & _t8;
    wire [3:0] _t10 = 4'd15;
    wire _t11 = c == _t10;
    wire _t12 = 1'd1;
    wire _t15 = _t11 ? _t12 : _t6;
    wire _t17 = ~up;
    wire _t18 = down & _t17;
    wire [3:0] _t19 = 4'd0;
    wire _t20 = c == _t19;
    wire _t21 = 1'd1;
    wire _t24 = _t20 ? _t21 : _t6;
    wire _t26 = _t18 ? _t24 : _t6;
    wire _t28 = _t9 ? _t15 : _t26;
    wire _t30 = clear ? _t6 : _t28;
    wire _t4 = _t30;
    wire [3:0] _t7 = 4'd0;
    wire [3:0] _t13 = 4'd1;
    wire [3:0] _t14 = c + _t13;
    wire [3:0] _t16 = _t11 ? c : _t14;
    wire [3:0] _t22 = 4'd1;
    wire [3:0] _t23 = c - _t22;
    wire [3:0] _t25 = _t20 ? c : _t23;
    wire [3:0] _t27 = _t18 ? _t25 : c;
    wire [3:0] _t29 = _t9 ? _t16 : _t27;
    wire [3:0] _t31 = clear ? _t7 : _t29;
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
