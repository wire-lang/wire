// delay::<2, bool, Pixel>  (rgb_to_ycbcr.wire)
`timescale 1ns / 1ns
module delay (
    input wire pix_clk,
    input wire x,
    output wire out
);
    reg x_s1;
    reg x_s2;
    always @(posedge pix_clk) begin
        x_s1 <= x;
        x_s2 <= x_s1;
    end
    assign out = x_s2;
endmodule
