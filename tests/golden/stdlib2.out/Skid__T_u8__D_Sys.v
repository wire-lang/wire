// Skid::<u<8>, Sys>  (<std>/stream.wire)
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
    wire out_full_t0 = src_valid & src_ready;
    wire out_full_t1 = ~out_full | dst_ready;
    wire [7:0] out_word_t0 = spare_full ? spare_word : out_full_t0 ? src_data : out_word;
    wire spare_full_t0 = out_full_t0 ? 1'b1 : spare_full;
    wire [7:0] out_word_t1 = out_full_t1 ? out_word_t0 : out_word;
    wire spare_full_t1 = out_full_t1 ? (spare_full ? 1'b0 : spare_full) : spare_full_t0;
    always @(posedge clk) begin
        if (rst) begin
            out_full <= 1'b0;
            spare_full <= 1'b0;
        end else begin
            out_full <= out_full_t1 ? (spare_full ? 1'b1 : out_full_t0) : out_full;
            spare_full <= spare_full_t1;
        end
    end
    always @(posedge clk) begin
        out_word <= out_word_t1;
        spare_word <= out_full_t1 ? spare_word : out_full_t0 ? src_data : spare_word;
    end
    assign src_ready = ~spare_full;
    assign dst_valid = out_full;
    assign dst_data = out_word;
endmodule
