// ColorConvert  (rgb_to_ycbcr.wire)
`timescale 1ns / 1ns
module ColorConvert (
    input wire pix_clk,
    // pixel: Rgb
    //   [23:16] r
    //   [15:8] g
    //   [7:0] b
    input wire [23:0] pixel,
    input wire valid,
    input wire hsync,
    input wire vsync,
    // out_pixel: YCbCr
    //   [23:16] y
    //   [15:8] cb
    //   [7:0] cr
    output wire [23:0] out_pixel,
    output wire out_valid,
    output wire out_hsync,
    output wire out_vsync
);
    wire [23:0] rgb_to_ycbcr_0_out;
    rgb_to_ycbcr rgb_to_ycbcr_0 (.pix_clk(pix_clk), .p(pixel), .out(rgb_to_ycbcr_0_out));
    wire delay_0_out;
    delay delay_0 (.pix_clk(pix_clk), .x(valid), .out(delay_0_out));
    wire delay_1_out;
    delay delay_1 (.pix_clk(pix_clk), .x(hsync), .out(delay_1_out));
    wire delay_2_out;
    delay delay_2 (.pix_clk(pix_clk), .x(vsync), .out(delay_2_out));
    assign out_pixel = rgb_to_ycbcr_0_out;
    assign out_valid = delay_0_out;
    assign out_hsync = delay_1_out;
    assign out_vsync = delay_2_out;
endmodule
