`timescale 1ns / 1ns
module Skid__T_u8__D_Sys (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg out_full;
    initial out_full = 1'd0;
    reg [7:0] out_word;
    reg spare_full;
    initial spare_full = 1'd0;
    reg [7:0] spare_word;
    wire _t10 = ~spare_full;
    wire _t3 = _t10;
    wire _t4 = out_full;
    wire [7:0] _t5 = out_word;
    wire _t11 = ~spare_full;
    wire _t12 = src_valid & _t11;
    wire _t13 = ~out_full;
    wire _t14 = _t13 | dst_ready;
    wire _t15 = 1'd1;
    wire _t16 = 1'd0;
    wire [7:0] _t17 = _t12 ? src_data : out_word;
    wire _t18 = spare_full ? _t15 : _t12;
    wire [7:0] _t19 = spare_full ? spare_word : _t17;
    wire _t20 = spare_full ? _t16 : spare_full;
    wire _t21 = 1'd1;
    wire _t22 = _t12 ? _t21 : spare_full;
    wire [7:0] _t23 = _t12 ? src_data : spare_word;
    wire _t24 = _t14 ? _t18 : out_full;
    wire [7:0] _t25 = _t14 ? _t19 : out_word;
    wire _t26 = _t14 ? _t20 : _t22;
    wire [7:0] _t27 = _t14 ? spare_word : _t23;
    always @(posedge clk) begin
        if (rst) begin
            out_full <= 1'd0;
            spare_full <= 1'd0;
        end else begin
            out_full <= _t24;
            spare_full <= _t26;
        end
    end
    always @(posedge clk) begin
        out_word <= _t25;
        spare_word <= _t27;
    end
    assign src_ready = _t3;
    assign dst_valid = _t4;
    assign dst_data = _t5;
endmodule
