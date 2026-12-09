// Top  (stream.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire dst_ready,
    output wire dst_valid,
    output wire [7:0] dst_data,
    output wire taken
);
    wire Skid_0_src_ready;
    wire Counter_0_out_valid;
    wire [7:0] Counter_0_out_data;
    Counter Counter_0 (
        .clk(clk),
        .rst(rst),
        .out_ready(Skid_0_src_ready),
        .out_valid(Counter_0_out_valid),
        .out_data(Counter_0_out_data)
    );
    wire Skid_1_src_ready;
    wire Skid_0_dst_valid;
    wire [7:0] Skid_0_dst_data;
    Skid__T_u8 Skid_0 (
        .clk(clk),
        .rst(rst),
        .src_valid(Counter_0_out_valid),
        .src_data(Counter_0_out_data),
        .dst_ready(Skid_1_src_ready),
        .src_ready(Skid_0_src_ready),
        .dst_valid(Skid_0_dst_valid),
        .dst_data(Skid_0_dst_data)
    );
    wire Skid_1_dst_valid;
    wire [7:0] Skid_1_dst_data;
    Skid__T_u8 Skid_1 (
        .clk(clk),
        .rst(rst),
        .src_valid(Skid_0_dst_valid),
        .src_data(Skid_0_dst_data),
        .dst_ready(dst_ready),
        .src_ready(Skid_1_src_ready),
        .dst_valid(Skid_1_dst_valid),
        .dst_data(Skid_1_dst_data)
    );
    assign dst_valid = Skid_1_dst_valid;
    assign dst_data = Skid_1_dst_data;
    assign taken = Skid_1_dst_valid & dst_ready;
endmodule
