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
    initial out_full = 1'b0;
    reg [7:0] out_word;
    reg spare_full;
    initial spare_full = 1'b0;
    reg [7:0] spare_word;
    wire _t10 = ~spare_full;
    wire _t12 = src_valid & _t10;
    wire _t14 = ~out_full | dst_ready;
    always @(posedge clk) begin
        if (rst) begin
            out_full <= 1'b0;
            spare_full <= 1'b0;
        end else begin
            out_full <= _t14 ? (spare_full ? 1'b1 : _t12) : out_full;
            spare_full <= _t14 ? (spare_full ? 1'b0 : spare_full) : _t12 ? 1'b1 : spare_full;
        end
    end
    always @(posedge clk) begin
        out_word <= _t14 ? (spare_full ? spare_word : _t12 ? src_data : out_word) : out_word;
        spare_word <= _t14 ? spare_word : _t12 ? src_data : spare_word;
    end
    assign src_ready = _t10;
    assign dst_valid = out_full;
    assign dst_data = out_word;
endmodule
