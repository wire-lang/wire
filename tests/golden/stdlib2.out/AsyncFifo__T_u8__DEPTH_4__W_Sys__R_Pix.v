// AsyncFifo::<u<8>, 4, Sys, Pix>  (<std>/cdc.wire)
`timescale 1ns / 1ns
module AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg [2:0] written;
    initial written = 3'd0;
    reg [31:0] words;
    reg [2:0] read;
    initial read = 3'd0;
    reg [7:0] head;
    wire [2:0] read_in_w_y;
    GrayCount__W_3__S_Pix__D_Sys read_in_w (
        .clk(clk),
        .rst(rst),
        .pclk(pclk),
        .prst(prst),
        .x(read),
        .y(read_in_w_y)
    );
    wire [2:0] written_in_r_y;
    GrayCount__W_3__S_Sys__D_Pix written_in_r (
        .clk(clk),
        .rst(rst),
        .pclk(pclk),
        .prst(prst),
        .x(written),
        .y(written_in_r_y)
    );
    wire full = written - read_in_w_y == 3'd4;
    wire written_t0 = src_valid & src_ready;
    wire [4:0] words_t0 = {written[1:0], 3'd0};
    wire [31:0] words_t1 = (words & ~(32'hff << words_t0)) | {24'd0, src_data} << words_t0;
    wire [31:0] words_t2 = written_t0 ? words_t1 : words;
    wire [2:0] next_read = dst_valid & dst_ready ? read + 3'd1 : read;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] head_t0 = words >> {next_read[1:0], 3'd0};
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            written <= 3'd0;
        end else begin
            written <= written_t0 ? written + 3'd1 : written;
        end
    end
    always @(posedge clk) begin
        words <= words_t2;
    end
    always @(posedge pclk) begin
        if (prst) begin
            read <= 3'd0;
        end else begin
            read <= next_read;
        end
    end
    always @(posedge pclk) begin
        head <= head_t0[7:0];
    end
    assign src_ready = ~full;
    assign dst_valid = read != written_in_r_y;
    assign dst_data = head;
endmodule
