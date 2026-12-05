`timescale 1ns / 1ns
module Skid__T_u8 (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg full;
    initial full = 1'd0;
    reg [7:0] held;
    wire _t8 = ~full;
    wire _t3 = _t8;
    wire _t9 = full | src_valid;
    wire _t4 = _t9;
    wire [7:0] _t10 = full ? held : src_data;
    wire [7:0] _t5 = _t10;
    wire _t11 = 1'd0;
    wire _t12 = dst_ready ? _t11 : full;
    wire _t13 = ~dst_ready;
    wire _t14 = src_valid & _t13;
    wire _t15 = 1'd1;
    wire _t16 = _t14 ? _t15 : full;
    wire [7:0] _t17 = _t14 ? src_data : held;
    wire _t18 = full ? _t12 : _t16;
    wire [7:0] _t19 = full ? held : _t17;
    always @(posedge clk) begin
        if (rst) begin
            full <= 1'd0;
        end else begin
            full <= _t18;
        end
    end
    always @(posedge clk) begin
        held <= _t19;
    end
    assign src_ready = _t3;
    assign dst_valid = _t4;
    assign dst_data = _t5;
endmodule
