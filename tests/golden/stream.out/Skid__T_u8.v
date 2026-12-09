// Skid::<u<8>>  (stream.wire)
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
    initial full = 1'b0;
    reg [7:0] held;
    wire full_t0 = src_valid & ~dst_ready;
    always @(posedge clk) begin
        if (rst) begin
            full <= 1'b0;
        end else begin
            full <= full ? (dst_ready ? 1'b0 : full) : full_t0 ? 1'b1 : full;
        end
    end
    always @(posedge clk) begin
        held <= full ? held : full_t0 ? src_data : held;
    end
    assign src_ready = ~full;
    assign dst_valid = full | src_valid;
    assign dst_data = full ? held : src_data;
endmodule
