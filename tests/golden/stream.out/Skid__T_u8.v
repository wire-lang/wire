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
    wire _t12 = dst_ready ? 1'd0 : full;
    wire _t13 = ~dst_ready;
    wire _t14 = src_valid & _t13;
    wire _t16 = _t14 ? 1'd1 : full;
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
    assign src_ready = ~full;
    assign dst_valid = full | src_valid;
    assign dst_data = full ? held : src_data;
endmodule
