`timescale 1ns / 1ns
module AsStream__T_u8 (
    input wire [7:0] data,
    input wire valid,
    input wire dst_ready,
    output wire ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    wire _t3 = dst_ready;
    wire _t4 = valid;
    wire [7:0] _t5 = data;
    assign ready = _t3;
    assign dst_valid = _t4;
    assign dst_data = _t5;
endmodule
